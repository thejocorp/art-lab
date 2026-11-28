//! Twitch chat on the Live page, read only. Joins the channel anonymously (a `justinfan` name, no token, as Live
//! Studio's stats did) over Twitch's IRC, only while OBS is up. Keeps the last 100 lines for a page that opens late
//! and sends each new one as a `chat` event.

use super::{LiveEvent, LiveState};
use serde::Serialize;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

const KEEP: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub name: String,
    /// `#rrggbb` or empty.
    pub color: String,
    pub text: String,
    /// `msg` (someone wrote) or `note` (a raid, a sub, ...).
    pub kind: &'static str,
    /// Twitch emotes in `text`: (emote id, first char, last char), counted in Unicode chars, in text order.
    pub emotes: Vec<(String, usize, usize)>,
}

/// The `emotes` tag (`25:0-4,12-16/1902:6-10`) as (id, first, last), in text order; odd parts are skipped.
fn emotes(tag: &str) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = tag
        .split('/')
        .filter_map(|e| e.split_once(':'))
        .flat_map(|(id, spans)| {
            spans.split(',').filter_map(move |sp| {
                let (a, b) = sp.split_once('-')?;
                Some((id.to_string(), a.parse().ok()?, b.parse().ok()?))
            })
        })
        .filter(|(_, a, b)| a <= b)
        .collect();
    out.sort_by_key(|e| e.1);
    out
}

#[derive(Default)]
pub struct Chat {
    lines: Mutex<VecDeque<Line>>,
}

impl Chat {
    pub fn recent(&self) -> Vec<Line> {
        self.lines.lock().unwrap().iter().cloned().collect()
    }
    /// A new live starts with an empty chat, and an ended live leaves none behind.
    pub fn clear(&self) {
        self.lines.lock().unwrap().clear();
    }
    pub(super) fn push(&self, l: Line) {
        let mut v = self.lines.lock().unwrap();
        if v.len() == KEEP {
            v.pop_front();
        }
        v.push_back(l);
    }
}

/// An IRC tag value: `\s` is a space, `\:` a semicolon, `\\` a backslash.
fn unescape(v: &str) -> String {
    let mut out = String::new();
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('s') => out.push(' '),
            Some(':') => out.push(';'),
            Some('r') | Some('n') => {}
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

/// One chat line from one IRC line (`@tags :prefix COMMAND #channel :text`); other lines give None.
pub fn parse(raw: &str) -> Option<Line> {
    let (tags, rest) = match raw.strip_prefix('@') {
        Some(r) => r.split_once(' ')?,
        None => ("", raw),
    };
    let tag = |k: &str| {
        tags.split(';')
            .find_map(|kv| kv.strip_prefix(k)?.strip_prefix('='))
            .map(unescape)
            .unwrap_or_default()
    };
    let rest = rest.strip_prefix(':')?;
    let (prefix, rest) = rest.split_once(' ')?;
    let (cmd, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    let text = rest
        .split_once(" :")
        .map(|(_, t)| t)
        .unwrap_or_default()
        .to_string();
    let name = match tag("display-name") {
        n if !n.is_empty() => n,
        _ => prefix.split('!').next().unwrap_or_default().to_string(),
    };
    match cmd {
        "PRIVMSG" => Some(Line {
            name,
            color: tag("color"),
            emotes: emotes(&tag("emotes")),
            text,
            kind: "msg",
        }),
        // raids, subs, gifts: Twitch writes the sentence itself
        "USERNOTICE" => {
            let sys = tag("system-msg");
            let text = if text.is_empty() {
                sys
            } else {
                format!("{sys} {text}")
            };
            Some(Line {
                name,
                color: tag("color"),
                text,
                kind: "note",
                emotes: Vec::new(),
            })
        }
        _ => None,
    }
}

/// One connection: join, answer PINGs, hand every chat line to `seen`. Ends when `keep` says so (checked at least
/// every 10 s), when the server closes, or after 6 min without a word (Twitch PINGs every ~5 min).
pub async fn read<R, W>(
    r: R,
    mut w: W,
    channel: &str,
    nick: &str,
    keep: impl Fn() -> bool,
    mut seen: impl FnMut(Line),
) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let hello = format!(
        "CAP REQ :twitch.tv/tags twitch.tv/commands\r\nPASS SCHMOOPIIE\r\nNICK {nick}\r\nJOIN #{}\r\n",
        channel.to_lowercase()
    );
    w.write_all(hello.as_bytes()).await?;
    let mut lines = r.lines();
    let mut heard = Instant::now();
    while keep() && heard.elapsed() < Duration::from_secs(360) {
        let Ok(next) = tokio::time::timeout(Duration::from_secs(10), lines.next_line()).await
        else {
            continue;
        };
        let Some(l) = next? else { return Ok(()) };
        heard = Instant::now();
        if let Some(p) = l.strip_prefix("PING") {
            w.write_all(format!("PONG{p}\r\n").as_bytes()).await?;
        } else if let Some(line) = parse(&l) {
            seen(line);
        }
    }
    Ok(())
}

/// a sound for a new chat line, no pop-up ("just a sound is fine").
const CHAT_SOUND: &str = "/usr/share/sounds/ocean/stereo/message-new-instant.oga";
/// A busy chat rings once per gap, not once per line.
const CHAT_SOUND_GAP: Duration = Duration::from_secs(3);

/// The player for the chat sound: on the user's speaker only (never a fallback, so it never reaches the stream); none
/// for their own lines or inside the gap.
pub(super) fn chat_sound<'a>(
    l: &Line,
    login: &str,
    speaker: &'a str,
    last: &mut Option<Instant>,
    now: Instant,
) -> Option<[&'a str; 10]> {
    if l.name.eq_ignore_ascii_case(login)
        || last.is_some_and(|t| now.duration_since(t) < CHAT_SOUND_GAP)
    {
        return None;
    }
    *last = Some(now);
    // the music player's props (WirePlumber kept a low stored volume for a role), unity volume, no gain
    Some([
        "pw-play",
        "--media-role",
        "Production",
        "-P",
        "{ state.restore-props = false node.dont-fallback = true }",
        "--volume",
        "1.0",
        "--target",
        speaker,
        CHAT_SOUND,
    ])
}

/// Twitch chat belongs in the box while OBS is up.
fn twitch_room(live: &LiveState) -> bool {
    live.obs.up()
}

/// The reader loop: connected to Twitch only while OBS is up and Twitch knows the channel.
pub async fn run(live: Arc<LiveState>, addr: String) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let Some(login) = live.twitch.login() else {
            continue;
        };
        if !twitch_room(&live) {
            continue;
        }
        let conn = match tokio::net::TcpStream::connect(&addr).await {
            Ok(c) => c,
            Err(e) => {
                tracing::debug!("live: chat connect: {e}");
                tokio::time::sleep(Duration::from_secs(25)).await;
                continue;
            }
        };
        let (r, w) = conn.into_split();
        let nick = format!("justinfan{}", 10_000 + std::process::id() % 80_000);
        let me = live.clone();
        let mut rang = None;
        let got = read(
            tokio::io::BufReader::new(r),
            w,
            &login,
            &nick,
            || twitch_room(&live),
            |l| {
                if let Some(argv) = chat_sound(&l, &login, &me.speaker, &mut rang, Instant::now()) {
                    me.runner.spawn(&argv);
                }
                me.chat.push(l.clone());
                let _ = me.events.send(LiveEvent {
                    name: "chat",
                    data: json!(l),
                });
            },
        )
        .await;
        if let Err(e) = got {
            tracing::debug!("live: chat: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn others_lines_ring_on_the_speaker_once_per_gap_and_jos_own_do_not() {
        let line = |name: &str| Line {
            name: name.into(),
            color: String::new(),
            text: "hi".into(),
            kind: "msg",
            emotes: vec![],
        };
        let (t0, mut last) = (Instant::now(), None);
        assert!(chat_sound(&line("Streamer_One"), "streamer_one", "spk", &mut last, t0).is_none());
        let argv = chat_sound(&line("Zeus_Fan"), "streamer_one", "spk", &mut last, t0).unwrap();
        assert_eq!(argv[7..], ["--target", "spk", CHAT_SOUND]);
        assert!(chat_sound(
            &line("Ares"),
            "streamer_one",
            "spk",
            &mut last,
            t0 + Duration::from_secs(1)
        )
        .is_none());
        assert!(chat_sound(
            &line("Ares"),
            "streamer_one",
            "spk",
            &mut last,
            t0 + CHAT_SOUND_GAP
        )
        .is_some());
    }

    #[test]
    fn messages_and_notes_parse() {
        let m = parse("@badge-info=;color=#1E90FF;display-name=Zeus_Fan;emotes= :zeus_fan!zeus_fan@zeus_fan.tmi.twitch.tv PRIVMSG #streamer_one :gg wp: nice rush").unwrap();
        assert_eq!(
            (m.name.as_str(), m.color.as_str(), m.text.as_str(), m.kind),
            ("Zeus_Fan", "#1E90FF", "gg wp: nice rush", "msg")
        );
        let n = parse("@display-name=Isis;msg-id=raid;system-msg=5\\sraiders\\sfrom\\sIsis\\shave\\sjoined! :tmi.twitch.tv USERNOTICE #streamer_one").unwrap();
        assert_eq!(
            (n.text.as_str(), n.kind),
            ("5 raiders from Isis have joined!", "note")
        );
        // no tags: the name comes from the prefix
        assert_eq!(
            parse(":bob!bob@bob.tmi.twitch.tv PRIVMSG #c :hi")
                .unwrap()
                .name,
            "bob"
        );
        // emotes: where each one sits, in chars (the é counts as one), in text order
        let e = parse("@display-name=A;emotes=25:9-13/emotesv2_ab12:0-3,15-18 :a!a@a.tmi.twitch.tv PRIVMSG #c :Hype é W Kappa Hype").unwrap();
        assert_eq!(
            e.emotes,
            [
                ("emotesv2_ab12".into(), 0, 3),
                ("25".into(), 9, 13),
                ("emotesv2_ab12".into(), 15, 18)
            ]
        );
        assert!(emotes("x:1-0/y/z:a-2").is_empty());
        assert!(parse(":tmi.twitch.tv 001 justinfan1 :Welcome, GLHF!").is_none());
        assert!(parse("PING :tmi.twitch.tv").is_none());
    }

    #[tokio::test]
    async fn joins_answers_ping_and_hands_over_lines() {
        let (mut server, client) = tokio::io::duplex(4096);
        let (cr, cw) = tokio::io::split(client);
        server
            .write_all(b"PING :tmi.twitch.tv\r\n:a!a@a.tmi.twitch.tv PRIVMSG #streamer :hello\r\n")
            .await
            .unwrap();
        let mut got = Vec::new();
        let reader = read(
            tokio::io::BufReader::new(cr),
            cw,
            "Streamer",
            "justinfan12345",
            || true,
            |l| got.push(l.text),
        );
        let talk = async {
            let mut buf = vec![0u8; 4096];
            let mut seen = String::new();
            while !seen.contains("PONG :tmi.twitch.tv") {
                let n = tokio::io::AsyncReadExt::read(&mut server, &mut buf)
                    .await
                    .unwrap();
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            drop(server); // the server closes: the reader ends
            seen
        };
        let (res, seen) = tokio::join!(reader, talk);
        res.unwrap();
        assert!(seen.contains("NICK justinfan12345\r\nJOIN #streamer\r\n"));
        assert!(!seen.contains("oauth")); // anonymous: no token ever goes out
        assert_eq!(got, ["hello"]);
    }
}
