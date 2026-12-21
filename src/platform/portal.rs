use std::{
    fs::File,
    io::{Cursor, Read},
    path::PathBuf,
};

use ashpd::{
    PortalError,
    desktop::{
        ResponseError,
        screenshot::{ScreenshotOptions, ScreenshotProxy},
    },
};
use futures_lite::future::or;
use image::{ImageDecoder, RgbaImage, codecs::png::PngDecoder};
use std::time::Duration;
use url::Url;

use super::{MAX_BYTES, MAX_EDGE, MAX_PIXELS, check_size};
use crate::{Error, Result, Trace};

pub(crate) fn portal_error(error: ashpd::Error) -> Error {
    match error {
        ashpd::Error::Response(ResponseError::Cancelled)
        | ashpd::Error::Portal(PortalError::Cancelled(_)) => Error::Cancelled,
        ashpd::Error::Portal(PortalError::NotAllowed(_)) => Error::Permission,
        ashpd::Error::Response(_) => Error::Capture,
        _ => Error::Unavailable,
    }
}

fn local_file(uri: &str) -> Result<PathBuf> {
    let url = Url::parse(uri).map_err(|_| Error::Capture)?;
    if url.scheme() != "file"
        || url.host().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Capture);
    }
    url.to_file_path().map_err(|_| Error::Capture)
}

fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::Capture);
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(MAX_PIXELS * 4);
    let decoder =
        PngDecoder::with_limits(Cursor::new(bytes), limits).map_err(|_| Error::Capture)?;
    check_size(decoder.dimensions())?;
    if decoder.total_bytes() > MAX_PIXELS * 4 {
        return Err(Error::Capture);
    }
    image::DynamicImage::from_decoder(decoder)
        .map(|img| img.into_rgba8())
        .map_err(|_| Error::Capture)
}

pub(crate) async fn until_cancelled<T>(
    cancel: &async_channel::Receiver<()>,
    operation: impl Future<Output = Result<T>>,
) -> Result<T> {
    or(
        async {
            let _ = cancel.recv().await;
            Err(Error::Cancelled)
        },
        operation,
    )
    .await
}

async fn request(cancel: &async_channel::Receiver<()>) -> Result<PathBuf> {
    // ashpd 的 screenshot 在收到 Response 后才交还 Request；使用独立连接，
    // 中途取消即可断开这个请求的 D-Bus 客户端，不影响宿主的会话总线。
    let bus = until_cancelled(cancel, async {
        ashpd::zbus::Connection::session()
            .await
            .map_err(|_| Error::Unavailable)
    })
    .await?;
    let result = until_cancelled(cancel, async {
        let proxy = ScreenshotProxy::with_connection(bus.clone())
            .await
            .map_err(portal_error)?;
        if proxy.version() < 2 {
            return Err(Error::Unavailable);
        }
        let options = ScreenshotOptions::default()
            .set_interactive(true)
            .set_modal(true);
        let response = proxy
            .screenshot(None, options)
            .await
            .map_err(portal_error)?
            .response()
            .map_err(portal_error)?;
        local_file(response.uri().as_str())
    })
    .await;
    or(
        async {
            let _ = bus.close().await;
        },
        async {
            async_io::Timer::after(Duration::from_secs(1)).await;
        },
    )
    .await;
    result
}

pub fn capture(trace: &Trace, cancel: async_channel::Receiver<()>) -> Result<RgbaImage> {
    trace.mark("portal_request");
    let path = pollster::block_on(request(&cancel))?;
    if cancel.is_closed() {
        return Err(Error::Cancelled);
    }
    let file = File::open(path).map_err(|_| Error::Capture)?;
    let meta = file.metadata().map_err(|_| Error::Capture)?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return Err(Error::Capture);
    }
    trace.mark("portal_readable");
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Capture)?;
    decode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_releases_an_unanswered_request() {
        let (tx, rx) = async_channel::bounded(1);
        let operation = async move {
            drop(tx);
            std::future::pending::<Result<()>>().await
        };
        let result = pollster::block_on(or(until_cancelled(&rx, operation), async {
            async_io::Timer::after(Duration::from_secs(1)).await;
            Err(Error::Capture)
        }));
        assert_eq!(result, Err(Error::Cancelled));
    }

    #[test]
    fn only_local_file_uris() {
        assert_eq!(
            local_file("file:///tmp/a%20b.png").unwrap(),
            PathBuf::from("/tmp/a b.png")
        );
        for uri in [
            "https://example.org/a.png",
            "file://remote/a.png",
            "file:///a?query",
            "not a uri",
        ] {
            assert!(local_file(uri).is_err());
        }
        assert!(decode(b"not a png").is_err());
    }
}
