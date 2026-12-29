//! Makes the MP3 stream for devices that can only play what comes: place, speed and effects are in it already.
use crate::audiofx::EffectsChain;
use gst::prelude::*;
use lectern_core::cast::server::Stream;

struct Stop(gst::Pipeline);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

pub fn mp3(stream: &Stream, out: &mut dyn FnMut(&[u8]) -> std::io::Result<()>) -> Result<(), String> {
    let text = |e: gst::glib::Error| e.to_string();
    let all = "filesrc name=src ! decodebin ! audioconvert name=entry ! audioresample name=next ! \
               audio/x-raw,rate=44100 ! lamemp3enc target=bitrate bitrate=160 cbr=true ! \
               fakesink name=sink sync=false signal-handoffs=true";
    let pipeline = gst::parse::launch(all).map_err(text)?.downcast::<gst::Pipeline>().map_err(|_| "no pipeline")?;
    let pipeline = Stop(pipeline);
    let part = |name: &str| pipeline.0.by_name(name).ok_or("incomplete pipeline");
    part("src")?.set_property("location", &stream.path);
    if let Some(effects) = &stream.effects {
        let fx = EffectsChain::new(None).map_err(|e| e.to_string())?;
        fx.apply(effects);
        let (entry, next) = (part("entry")?, part("next")?);
        entry.unlink(&next);
        pipeline.0.add(&fx.bin).map_err(|e| e.to_string())?;
        gst::Element::link_many([&entry, fx.bin.upcast_ref(), &next]).map_err(|e| e.to_string())?;
    }
    // a full channel holds the pipeline back, so it runs at the pace of the device
    let (send, receive) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
    let begun = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let b = begun.clone();
    part("sink")?.connect("handoff", false, move |args| {
        let buffer = args.get(1).and_then(|v| v.get::<gst::Buffer>().ok())?;
        if b.load(std::sync::atomic::Ordering::Relaxed)
            && let Ok(data) = buffer.map_readable()
        {
            let _ = send.send(data.to_vec());
        }
        None
    });
    let bus = pipeline.0.bus().ok_or("no messages")?;
    let wait = |seconds: u64| -> Result<(), String> {
        let done = pipeline.0.state(gst::ClockTime::from_seconds(seconds)).0;
        done.map(|_| ()).map_err(|_| format!("cannot decode {}", stream.path))
    };
    let _ = pipeline.0.set_state(gst::State::Paused);
    wait(10)?;
    begun.store(true, std::sync::atomic::Ordering::Relaxed);
    if stream.start > 0.05 || (stream.rate - 1.0).abs() > 0.01 {
        let start = gst::ClockTime::from_nseconds((stream.start.max(0.0) * 1e9) as u64);
        let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE;
        let none = gst::ClockTime::NONE;
        let done = pipeline.0.seek(stream.rate, flags, gst::SeekType::Set, start, gst::SeekType::None, none);
        done.map_err(|e| e.to_string())?;
        wait(10)?;
    }
    pipeline.0.set_state(gst::State::Playing).map_err(|e| e.to_string())?;
    loop {
        match receive.recv_timeout(std::time::Duration::from_millis(500)) {
            Ok(data) => {
                if out(&data).is_err() {
                    drop(receive); // the device hung up; lets a waiting handoff go on
                    return Ok(());
                }
            }
            Err(_) => {
                if let Some(m) = bus.pop_filtered(&[gst::MessageType::Eos, gst::MessageType::Error]) {
                    while let Ok(data) = receive.try_recv() {
                        if out(&data).is_err() {
                            break;
                        }
                    }
                    return match m.view() {
                        gst::MessageView::Error(e) => Err(e.error().to_string()),
                        _ => Ok(()),
                    };
                }
            }
        }
    }
}
