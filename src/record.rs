//! Keeps a stream from the network as a file, just as it comes, over a connection of its own.
use crate::media::av_error;
use anyhow::{bail, Result};
use ffmpeg_sys_next as ff;
use std::ffi::{c_int, c_void, CString};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

pub struct Recording {
    pub url: String,
    stop: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
    rx: Receiver<Result<PathBuf>>,
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        // The end of the file is still to be written.
        let _ = self.rx.recv_timeout(std::time::Duration::from_secs(3));
    }
}

/// A free name in the folder of the clips.
fn name(dir: &Path, title: &str) -> PathBuf {
    let title: String = title.chars().map(|c| if c.is_control() || "<>:\"/\\|?*.".contains(c) { ' ' } else { c }).take(80).collect();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = if title.is_empty() { "Stream".into() } else { title };
    (1..).map(|n| dir.join(if n == 1 { format!("{title}.mkv") } else { format!("{title} ({n}).mkv") })).find(|p| !p.exists()).unwrap()
}

impl Recording {
    pub fn start(url: &str, title: &str, from: f64, dir: &Path) -> Self {
        let (stop, bytes) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let (tx, rx) = std::sync::mpsc::channel();
        let (u, t, d, s, b) = (url.to_string(), title.to_string(), dir.to_path_buf(), stop.clone(), bytes.clone());
        std::thread::spawn(move || {
            let out = std::fs::create_dir_all(&d).map(|_| name(&d, &t));
            _ = tx.send(out.map_err(Into::into).and_then(|o| unsafe { keep(&u, from, &o, &s, &b) }.map(|_| o)));
        });
        Self { url: url.into(), stop, bytes, rx }
    }

    /// Ends it; the result comes a moment later.
    pub fn finish(&self) {
        self.stop.store(true, SeqCst);
    }

    pub fn megabytes(&self) -> f64 {
        self.bytes.load(SeqCst) as f64 / 1e6
    }

    pub fn result(&self) -> Option<Result<PathBuf>> {
        self.rx.try_recv().ok()
    }
}

unsafe extern "C" fn stopped(s: *mut c_void) -> c_int {
    (*(s as *const AtomicBool)).load(SeqCst) as c_int
}

struct Open(*mut ff::AVFormatContext, *mut ff::AVFormatContext, *mut ff::AVPacket);
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            ff::av_packet_free(&mut self.2);
            ff::avformat_close_input(&mut self.0);
            if !self.1.is_null() {
                ff::avio_closep(&mut (*self.1).pb);
                ff::avformat_free_context(self.1);
            }
        }
    }
}

unsafe fn keep(url: &str, from: f64, out: &Path, stop: &AtomicBool, bytes: &AtomicU64) -> Result<()> {
    let check = |e: c_int| if e < 0 { Err(anyhow::anyhow!("{}", av_error(e))) } else { Ok(()) };
    let mut fmt = ff::avformat_alloc_context();
    (*fmt).interrupt_callback = ff::AVIOInterruptCB { callback: Some(stopped), opaque: stop as *const _ as *mut _ };
    let mut o = null_mut();
    if url.starts_with("http") {
        for (k, v) in [(c"reconnect", c"1"), (c"reconnect_streamed", c"1"), (c"rw_timeout", c"15000000")] {
            ff::av_dict_set(&mut o, k.as_ptr(), v.as_ptr(), 0);
        }
    }
    let e = ff::avformat_open_input(&mut fmt, CString::new(url)?.as_ptr(), null(), &mut o);
    ff::av_dict_free(&mut o);
    check(e)?;
    let mut w = Open(fmt, null_mut(), ff::av_packet_alloc());
    check(ff::avformat_find_stream_info(fmt, null_mut()))?;
    if (*fmt).duration > 0 && from > 1.0 {
        let base = if (*fmt).start_time == ff::AV_NOPTS_VALUE { 0 } else { (*fmt).start_time };
        ff::av_seek_frame(fmt, -1, (from * 1e6) as i64 + base, ff::AVSEEK_FLAG_BACKWARD as c_int);
    }
    let path = CString::new(out.to_string_lossy().as_bytes())?;
    check(ff::avformat_alloc_output_context2(&mut w.1, null(), c"matroska".as_ptr(), path.as_ptr()))?;
    let main = ff::av_find_best_stream(fmt, ff::AVMediaType::AVMEDIA_TYPE_VIDEO, -1, -1, null_mut(), 0);
    let mut map = vec![-1; (*fmt).nb_streams as usize];
    for (i, m) in map.iter_mut().enumerate() {
        let st = *(*fmt).streams.add(i);
        let c = (*st).codecpar;
        let kind = (*c).codec_type;
        use ff::AVMediaType::*;
        // Of several qualities of the same picture, the one that is seen.
        let wanted = i as i32 == main || matches!(kind, AVMEDIA_TYPE_AUDIO | AVMEDIA_TYPE_SUBTITLE);
        if !wanted || ff::avformat_query_codec((*w.1).oformat, (*c).codec_id, ff::FF_COMPLIANCE_NORMAL) != 1 {
            (*st).discard = ff::AVDiscard::AVDISCARD_ALL;
            continue;
        }
        let n = ff::avformat_new_stream(w.1, null());
        check(ff::avcodec_parameters_copy((*n).codecpar, c))?;
        (*(*n).codecpar).codec_tag = 0;
        (*n).time_base = (*st).time_base;
        ((*n).avg_frame_rate, (*n).sample_aspect_ratio) = ((*st).avg_frame_rate, (*st).sample_aspect_ratio);
        ff::av_dict_copy(&mut (*n).metadata, (*st).metadata, 0);
        *m = (*n).index;
    }
    if (*w.1).nb_streams == 0 {
        bail!("There is nothing in this stream that can be kept");
    }
    check(ff::avio_open(&mut (*w.1).pb, path.as_ptr(), ff::AVIO_FLAG_WRITE as c_int))?;
    check(ff::avformat_write_header(w.1, null_mut()))?;
    let micro = ff::AVRational { num: 1, den: 1_000_000 };
    let (mut base, mut any) = (None::<i64>, false);
    while !stop.load(SeqCst) {
        let e = ff::av_read_frame(fmt, w.2);
        if e == ff::AVERROR(ff::EAGAIN) {
            std::thread::sleep(std::time::Duration::from_millis(10));
            continue;
        }
        if e < 0 {
            break;
        }
        let i = (*w.2).stream_index as usize;
        let Some(to) = map.get(i).copied().filter(|m| *m >= 0) else {
            ff::av_packet_unref(w.2);
            continue;
        };
        let tb = (**(*fmt).streams.add(i)).time_base;
        let t = if (*w.2).dts != ff::AV_NOPTS_VALUE { (*w.2).dts } else { (*w.2).pts };
        let key = (*w.2).flags & ff::AV_PKT_FLAG_KEY as c_int != 0;
        if t != ff::AV_NOPTS_VALUE {
            let t = ff::av_rescale_q(t, tb, micro);
            // It begins with a whole picture.
            if base.is_none() && (main < 0 || (i as i32 == main && key)) {
                base = Some(t);
            }
            if let Some(b) = base.filter(|b| t >= *b) {
                let by = ff::av_rescale_q(b, micro, tb);
                for v in [&mut (*w.2).pts, &mut (*w.2).dts] {
                    if *v != ff::AV_NOPTS_VALUE {
                        *v -= by;
                    }
                }
                let n = *(*w.1).streams.add(to as usize);
                ff::av_packet_rescale_ts(w.2, tb, (*n).time_base);
                ((*w.2).stream_index, (*w.2).pos) = (to, -1);
                bytes.fetch_add((*w.2).size as u64, SeqCst);
                // A packet out of order is left out; a full disk ends it.
                let e = ff::av_interleaved_write_frame(w.1, w.2);
                any |= e >= 0;
                if e < 0 && e != ff::AVERROR(ff::EINVAL) {
                    check(e)?;
                }
                continue;
            }
        }
        ff::av_packet_unref(w.2);
    }
    check(ff::av_write_trailer(w.1))?;
    drop(w);
    if !any {
        let _ = std::fs::remove_file(out);
        bail!("Nothing came from the stream");
    }
    Ok(())
}
