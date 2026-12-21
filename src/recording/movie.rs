use super::*;
use mp4::{AvcConfig, Mp4Config, Mp4Sample, Mp4Writer};
use openh264::{
    OpenH264API, Timestamp,
    encoder::{BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod},
    formats::{RgbaSliceU8, YUVBuffer},
};
use std::fs::File;

/// 编码时只保留一个尚不知道持续时长的样本，静止画面最后一帧延伸到停止时刻。
pub(super) struct Movie<'a> {
    writer: Mp4Writer<&'a mut File>,
    encoder: Encoder,
    pending: Option<Mp4Sample>,
    region: Region,
    yuv: YUVBuffer,
}
impl<'a> Movie<'a> {
    pub fn new(file: &'a mut File, r: Region) -> Result<Self> {
        let (w, h) = dimensions(r);
        let config = Mp4Config {
            major_brand: "isom".parse().unwrap(),
            minor_version: 512,
            compatible_brands: vec!["isom".parse().unwrap(), "avc1".parse().unwrap()],
            timescale: 1000,
        };
        let writer = Mp4Writer::write_start(file, &config).map_err(|_| Error::Output)?;
        let cfg = EncoderConfig::new()
            .bitrate(BitRate::from_bps(5_000_000))
            .max_frame_rate(FrameRate::from_hz(30.))
            .skip_frames(true)
            .intra_frame_period(IntraFramePeriod::from_num_frames(90));
        let encoder =
            Encoder::with_api_config(OpenH264API::from_source(), cfg).map_err(|_| Error::Output)?;
        Ok(Self {
            writer,
            encoder,
            pending: None,
            region: r,
            yuv: YUVBuffer::new(w as usize, h as usize),
        })
    }
    fn flush(&mut self, end: u64) -> Result<u64> {
        let mut sample = self.pending.take().ok_or(Error::Capture)?;
        sample.duration = end
            .saturating_sub(sample.start_time)
            .max(1)
            .try_into()
            .map_err(|_| Error::Output)?;
        self.writer
            .write_sample(1, &sample)
            .map_err(|_| Error::Output)?;
        Ok(sample.start_time + sample.duration as u64)
    }
    pub fn push(&mut self, mut image: RgbaImage, pts: u64) -> Result<()> {
        if image.dimensions() != (self.region.width, self.region.height) {
            return Err(Error::Capture);
        }
        if self.pending.as_ref().is_some_and(|s| pts <= s.start_time) {
            return Ok(());
        }
        let (w, h) = dimensions(self.region);
        let (sw, sh) = scaled(self.region);
        if (sw, sh) != image.dimensions() {
            image = image::imageops::resize(&image, sw, sh, image::imageops::FilterType::Nearest);
        }
        if (w, h) != (sw, sh) {
            let mut padded = RgbaImage::new(w, h);
            image::imageops::replace(&mut padded, &image, 0, 0);
            image = padded;
        }
        self.yuv
            .read_rgba8(RgbaSliceU8::new(&image, (w as usize, h as usize)));
        let bitstream = self
            .encoder
            .encode_at(&self.yuv, Timestamp::from_millis(pts))
            .map_err(|_| Error::Output)?;
        let mut payload = Vec::new();
        let mut sps = None;
        let mut pps = None;
        let mut key = false;
        // OpenH264 输出 Annex B；MP4 的 AVC 样本使用大端长度，参数集存入 avcC。
        for i in 0..bitstream.num_layers() {
            let layer = bitstream.layer(i).ok_or(Error::Output)?;
            for j in 0..layer.nal_count() {
                let unit = layer.nal_unit(j).ok_or(Error::Output)?;
                let nal = unit
                    .strip_prefix(&[0, 0, 0, 1])
                    .or_else(|| unit.strip_prefix(&[0, 0, 1]))
                    .ok_or(Error::Output)?;
                match nal.first().ok_or(Error::Output)? & 31 {
                    7 => {
                        sps = Some(nal.to_vec());
                        continue;
                    }
                    8 => {
                        pps = Some(nal.to_vec());
                        continue;
                    }
                    5 => key = true,
                    _ => {}
                }
                payload.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                payload.extend_from_slice(nal);
            }
        }
        if payload.is_empty() && self.pending.is_some() {
            return Ok(());
        }
        if self.pending.is_none() {
            if !key {
                return Err(Error::Output);
            }
            let track = AvcConfig {
                width: w as u16,
                height: h as u16,
                seq_param_set: sps.ok_or(Error::Output)?,
                pic_param_set: pps.ok_or(Error::Output)?,
            };
            self.writer
                .add_track(&track.into())
                .map_err(|_| Error::Output)?;
        } else {
            self.flush(pts)?;
        }
        self.pending = Some(Mp4Sample {
            start_time: pts,
            duration: 0,
            rendering_offset: 0,
            is_sync: key,
            bytes: payload.into(),
        });
        Ok(())
    }
    pub fn finish(mut self, ms: u64) -> Result<u64> {
        let actual = self.flush(ms)?;
        self.writer.write_end().map_err(|_| Error::Output)?;
        Ok(actual)
    }
}

#[test]
fn silent_avc_odd_region_static_tail() {
    let mut f = tempfile::tempfile().unwrap();
    let r = Region {
        x: 0,
        y: 0,
        width: 129,
        height: 65,
    };
    let mut movie = Movie::new(&mut f, r).unwrap();
    for pts in [0, 34, 160] {
        movie
            .push(
                RgbaImage::from_pixel(129, 65, image::Rgba([pts as u8, 100, 255, 255])),
                pts,
            )
            .unwrap();
    }
    assert_eq!(movie.finish(15000).unwrap(), 15000);
    use std::io::Seek;
    f.rewind().unwrap();
    let len = f.metadata().unwrap().len();
    let reader = mp4::Mp4Reader::read_header(f, len).unwrap();
    assert_eq!(reader.tracks().len(), 1);
    let track = &reader.tracks()[&1];
    assert_eq!(
        (track.width(), track.height(), track.sample_count()),
        (130, 66, 3)
    );
    assert_eq!(reader.duration(), Duration::from_secs(15));
}
