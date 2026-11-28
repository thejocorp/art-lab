//! People in calls on the PC: off stream (speaker) or on stream (OBS "Desktop sound"), and private talk.

use super::audio::{self, MicMode, Sink, SinkInput};
use super::LiveState;
use crate::api::ApiError;
use serde::Serialize;

/// Apps whose sound counts as a call.
pub const CALL_APPS: [&str; 7] = [
    "ZapZap",
    "WEBRTC VoiceEngine",
    "Discord",
    "Element",
    "Signal",
    "Mumble",
    "TeamSpeak",
];

/// The sink OBS hears as "Desktop sound". It exists only while OBS runs.
pub const STREAM_SINK: &str = "stream_desktop";

#[derive(Default)]
pub struct CallsState {
    pub on_stream: bool,
    /// Some(the mic mode to bring back) while a private talk runs.
    pub private: Option<MicMode>,
    pub apps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CallsView {
    pub on_stream: bool,
    pub private: bool,
    pub apps: Vec<String>,
}

impl CallsState {
    pub fn view(&self) -> CallsView {
        CallsView {
            on_stream: self.on_stream,
            private: self.private.is_some(),
            apps: self.apps.clone(),
        }
    }
}

/// Where call sound should go: `stream_desktop` only when sharing and not in a private talk and the sink exists
/// (OBS runs), else the speaker; None when not even the speaker exists.
pub fn wanted_sink<'a>(
    on_stream: bool,
    private: bool,
    sinks: &'a [Sink],
    speaker: &str,
) -> Option<&'a Sink> {
    let by_name = |n: &str| sinks.iter().find(|s| s.name == n);
    if on_stream && !private {
        if let Some(s) = by_name(STREAM_SINK) {
            return Some(s);
        }
    }
    by_name(speaker)
}

/// Which sink-inputs to move to `want`, and who is in a call. Game, music, speeches and OBS are never touched:
/// only inputs whose application.name is a call app count, and only one that sits elsewhere moves.
pub fn plan_moves<'a>(inputs: &'a [SinkInput], want: &Sink) -> (Vec<&'a SinkInput>, Vec<String>) {
    let calls: Vec<&SinkInput> = inputs
        .iter()
        .filter(|i| CALL_APPS.contains(&i.app.as_str()))
        .collect();
    let mut apps: Vec<String> = calls
        .iter()
        .map(|i| {
            if i.app == "WEBRTC VoiceEngine" {
                "Discord"
            } else {
                i.app.as_str()
            }
            .to_string()
        })
        .collect();
    apps.sort();
    apps.dedup();
    (
        calls.into_iter().filter(|i| i.sink != want.index).collect(),
        apps,
    )
}

/// Moves every call app's sound where it belongs and notes who is in a call. Every 5 s while Art Lab owns the
/// loops, and right after the user changes a switch.
pub async fn route(live: &LiveState) {
    let (on_stream, private) = {
        let c = live.calls.lock().unwrap();
        (c.on_stream, c.private.is_some())
    };
    let sinks = audio::sinks(live.runner.as_ref()).await;
    let Some(want) = wanted_sink(on_stream, private, &sinks, &live.speaker) else {
        return;
    };
    let inputs = audio::sink_inputs(live.runner.as_ref()).await;
    let (moves, apps) = plan_moves(&inputs, want);
    for m in moves {
        audio::move_sink_input(live.runner.as_ref(), &m.index, &want.name).await;
    }
    live.calls.lock().unwrap().apps = apps;
}

pub async fn set_on_stream(live: &LiveState, on: bool) {
    live.calls.lock().unwrap().on_stream = on;
    route(live).await;
}

/// Private talk: the user's mic goes quiet and callers stay off the stream. Off brings the mic back as it was
/// (a muted mic stays muted).
pub async fn private_talk(live: &LiveState, on: bool) -> Result<(), ApiError> {
    if on {
        let had = live.calls.lock().unwrap().private;
        if had.is_none() {
            let mode = audio::mic_mode(&live.obs).await.unwrap_or(MicMode::Normal);
            live.calls.lock().unwrap().private = Some(mode);
        }
        audio::set_mic(&live.obs, MicMode::Muted)
            .await
            .map_err(super::scenes::obs_err)?;
    } else {
        let back = live.calls.lock().unwrap().private.take();
        if let Some(mode @ (MicMode::Normal | MicMode::Effect)) = back {
            audio::set_mic(&live.obs, mode)
                .await
                .map_err(super::scenes::obs_err)?;
        }
    }
    route(live).await;
    Ok(())
}

/// The user picks a voice by hand: that ends a private talk.
pub async fn set_mic(live: &LiveState, mode: MicMode) -> Result<(), ApiError> {
    audio::set_mic(&live.obs, mode)
        .await
        .map_err(super::scenes::obs_err)?;
    let was_private = live.calls.lock().unwrap().private.take().is_some();
    if was_private {
        route(live).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINKS: &str = include_str!("../../tests/fixtures/pactl-short-sinks.txt");
    const INPUTS: &str = include_str!("../../tests/fixtures/pactl-sink-inputs.txt");
    const SPEAKER: &str = "alsa_output.usb-speaker-00.analog-stereo";

    fn name(s: Option<&Sink>) -> Option<&str> {
        s.map(|s| s.name.as_str())
    }

    #[test]
    fn wanted_sink_follows_share_private_and_what_exists() {
        let all = audio::parse_sinks(SINKS);
        let no_obs: Vec<Sink> = all
            .iter()
            .filter(|s| s.name != STREAM_SINK)
            .cloned()
            .collect();
        assert_eq!(
            name(wanted_sink(true, false, &all, SPEAKER)),
            Some(STREAM_SINK)
        );
        assert_eq!(name(wanted_sink(true, true, &all, SPEAKER)), Some(SPEAKER)); // private talk keeps callers off
        assert_eq!(
            name(wanted_sink(false, false, &all, SPEAKER)),
            Some(SPEAKER)
        );
        assert_eq!(
            name(wanted_sink(true, false, &no_obs, SPEAKER)),
            Some(SPEAKER)
        ); // OBS is closed
        assert_eq!(wanted_sink(true, false, &[], SPEAKER), None); // nothing to move to
    }

    #[test]
    fn only_call_apps_move_and_only_when_elsewhere() {
        let sinks = audio::parse_sinks(SINKS);
        let inputs = audio::parse_sink_inputs(INPUTS);
        let stream = wanted_sink(true, false, &sinks, SPEAKER).unwrap();
        let (moves, apps) = plan_moves(&inputs, stream);
        // Discord (86) is on the speaker and moves; ZapZap (107) is already on stream_desktop; Brave, the game and
        // the music player are never touched
        assert_eq!(
            moves.iter().map(|m| m.index.as_str()).collect::<Vec<_>>(),
            ["86"]
        );
        assert_eq!(apps, ["Discord", "ZapZap"]);
        let speaker = wanted_sink(false, false, &sinks, SPEAKER).unwrap();
        let (moves, _) = plan_moves(&inputs, speaker);
        assert_eq!(
            moves.iter().map(|m| m.index.as_str()).collect::<Vec<_>>(),
            ["107"]
        );
    }
}
