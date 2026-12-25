// 环境中的 RUSTFLAGS 可能覆盖工作区配置，不能悄悄产出依赖 VC++ 运行库的模块。
#[cfg(all(
    target_os = "windows",
    target_arch = "x86_64",
    target_env = "msvc",
    not(target_feature = "crt-static")
))]
compile_error!("Windows x64 MSVC 原生模块必须启用 -C target-feature=+crt-static");

use napi::{
    Env, Result, Task,
    bindgen_prelude::{AsyncTask, Buffer},
};
use napi_derive::napi;
use snapkit::{Capture, HostAction, Output, PendingCapture, SnapKit};

fn js_error(error: snapkit::Error) -> napi::Error {
    napi::Error::from_reason(error.name())
}

#[napi]
pub struct Engine(SnapKit);

#[napi]
impl Engine {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self(SnapKit::new())
    }
    #[napi]
    pub fn init(&self) -> Result<AsyncTask<InitTask>> {
        Ok(AsyncTask::new(InitTask(
            self.0.start_init().map_err(js_error)?,
        )))
    }
    #[napi]
    pub fn pump_events(&self) {
        #[cfg(target_os = "macos")]
        self.0.pump_events();
    }
    #[napi]
    pub fn has_pins(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.0.has_pins()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }
    #[napi]
    #[allow(clippy::too_many_arguments)] // 与 JS 封装的原生位置参数一一对应。
    pub fn capture_with_actions(
        &self,
        mode: String,
        path: Option<String>,
        names: Vec<String>,
        tooltips: Option<bool>,
        locale: Option<String>,
        disabled_features: Option<Vec<String>>,
        magnifier: Option<bool>,
    ) -> Result<AsyncTask<CaptureTask>> {
        #[cfg(target_os = "macos")]
        let received = Some(std::time::Instant::now());
        #[cfg(not(target_os = "macos"))]
        let received = None;
        let output = match (mode.as_str(), path) {
            ("png", None) => Output::Png,
            ("clipboard", None) => Output::Clipboard,
            ("file", Some(p)) if std::path::Path::new(&p).is_absolute() && !p.contains('\0') => {
                Output::File(p.into())
            }
            _ => return Err(js_error(snapkit::Error::Argument)),
        };
        let actions = names
            .iter()
            .map(|name| match name.as_str() {
                "ocr" => Ok(HostAction::Ocr),
                "translate" => Ok(HostAction::Translate),
                "share" => Ok(HostAction::Share),
                _ => Err(js_error(snapkit::Error::Argument)),
            })
            .collect::<Result<Vec<_>>>()?;
        let ui = snapkit::UiOptions {
            tooltips: tooltips.unwrap_or(false),
            locale: match locale.as_deref() {
                None | Some("zh-CN") => snapkit::Locale::ZhCn,
                Some("en-US") => snapkit::Locale::EnUs,
                _ => return Err(js_error(snapkit::Error::Argument)),
            },
        };
        let mut local = snapkit::LocalFeatures::default();
        for name in disabled_features.unwrap_or_default() {
            match name.as_str() {
                "scroll" => local.scroll = false,
                "pin" => local.pin = false,
                "saveAs" => local.save_as = false,
                _ => return Err(js_error(snapkit::Error::Argument)),
            }
        }
        let request = self
            .0
            .with_magnifier(magnifier.unwrap_or(true))
            .start_with_features_at(output, &actions, ui, local, received)
            .map_err(js_error)?;
        Ok(AsyncTask::new(CaptureTask(Some(request))))
    }
    #[napi]
    pub fn cancel(&self) -> bool {
        self.0.cancel()
    }
    #[napi]
    pub fn recording_available(&self) -> bool {
        SnapKit::recording_available()
    }
    #[napi]
    pub fn begin_recording(&self, opts: VideoOptions) -> Result<VideoSession> {
        let mut options = snapkit::RecordingOptions::new(opts.path);
        options.mode = match opts.mode.as_str() {
            "region" => snapkit::RecordingMode::Region,
            "display" => snapkit::RecordingMode::Display,
            _ => return Err(js_error(snapkit::Error::Argument)),
        };
        options.cursor = opts.cursor;
        options.countdown_sec = opts
            .countdown_sec
            .try_into()
            .map_err(|_| js_error(snapkit::Error::Argument))?;
        options.max_duration_ms = opts.max_duration_ms.map(|ms| ms as u64);
        options.locale = match opts.locale.as_str() {
            "en-US" => snapkit::Locale::EnUs,
            "zh-CN" => snapkit::Locale::ZhCn,
            _ => return Err(js_error(snapkit::Error::Argument)),
        };
        let pending = self.0.start_recording(options).map_err(js_error)?;
        Ok(VideoSession {
            control: pending.control(),
            pending: Some(pending),
        })
    }
}
impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

pub struct InitTask(std::sync::mpsc::Receiver<snapkit::Result<()>>);
impl Task for InitTask {
    type Output = ();
    type JsValue = napi::JsUndefined;
    fn compute(&mut self) -> Result<()> {
        self.0
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap_or(Err(snapkit::Error::Unavailable))
            .map_err(js_error)
    }
    fn resolve(&mut self, env: Env, _: ()) -> Result<Self::JsValue> {
        env.get_undefined()
    }
}

// 与 JS 包装层同步变更；不依赖同一发布版本中可能重复的 semver。
#[napi]
pub fn api_version() -> u32 {
    5
}

#[napi(object)]
pub struct VideoOptions {
    pub path: String,
    pub mode: String,
    pub cursor: bool,
    pub countdown_sec: u32,
    pub max_duration_ms: Option<f64>,
    pub locale: String,
}
#[napi(object)]
pub struct VideoResult {
    pub path: String,
    pub duration_ms: f64,
    pub width: u32,
    pub height: u32,
    pub size_bytes: f64,
    pub reason: String,
}
#[napi]
pub struct VideoSession {
    control: snapkit::RecordingControl,
    pending: Option<snapkit::Recording>,
}
#[napi]
impl VideoSession {
    #[napi]
    pub fn started(&self) -> bool {
        self.control.started()
    }
    #[napi]
    pub fn stop(&self) -> bool {
        self.control.stop()
    }
    #[napi]
    pub fn cancel(&self) -> bool {
        self.control.cancel()
    }
    #[napi]
    pub fn finish(&mut self) -> Result<AsyncTask<VideoTask>> {
        Ok(AsyncTask::new(VideoTask(Some(
            self.pending
                .take()
                .ok_or_else(|| js_error(snapkit::Error::Argument))?,
        ))))
    }
}
pub struct VideoTask(Option<snapkit::Recording>);
impl Task for VideoTask {
    type Output = snapkit::RecordingResult;
    type JsValue = VideoResult;
    fn compute(&mut self) -> Result<Self::Output> {
        self.0
            .take()
            .ok_or_else(|| js_error(snapkit::Error::Unavailable))?
            .wait()
            .map_err(js_error)
    }
    fn resolve(&mut self, _env: Env, r: Self::Output) -> Result<Self::JsValue> {
        Ok(VideoResult {
            path: r.path.to_string_lossy().into_owned(),
            duration_ms: r.duration_ms as f64,
            width: r.width,
            height: r.height,
            size_bytes: r.size_bytes as f64,
            reason: match r.reason {
                snapkit::StopReason::Stopped => "stopped",
                snapkit::StopReason::Limit => "limit",
            }
            .into(),
        })
    }
}

#[napi(object)]
pub struct Reply {
    pub data: Option<Buffer>,
    pub action: Option<String>,
}

pub struct CaptureTask(Option<PendingCapture>);
impl Task for CaptureTask {
    type Output = Capture;
    type JsValue = Reply;
    fn compute(&mut self) -> Result<Capture> {
        self.0
            .take()
            .ok_or_else(|| js_error(snapkit::Error::Unavailable))?
            .wait()
            .map_err(js_error)
    }
    fn resolve(&mut self, _env: Env, result: Capture) -> Result<Self::JsValue> {
        let (data, action) = match result {
            Capture::Png { bytes, .. } => (Some(bytes.into()), None),
            Capture::Copied | Capture::Saved => (None, None),
            Capture::Handled => (None, Some("handled".into())),
            Capture::Action { action, bytes } => {
                let name = match action {
                    HostAction::Ocr => "ocr",
                    HostAction::Translate => "translate",
                    HostAction::Share => "share",
                };
                (Some(bytes.into()), Some(name.into()))
            }
        };
        Ok(Reply { data, action })
    }
}

#[napi]
pub fn build_id() -> &'static str {
    option_env!("SNAPKIT_BUILD_ID").unwrap_or("development")
}

#[napi]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
