//! femcord — minimalistyczny klient Discorda (bot token).
//! Użycie: DISCORD_TOKEN=... femcord <channel_id>
//! Wiadomości z kanału wypisuje na stdout, a każda linia ze stdin jest wysyłana na kanał.

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{env, error::Error, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time,
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

const API: &str = "https://discord.com/api/v10";
const GATEWAY: &str = "wss://gateway.discord.gg/?v=10&encoding=json";
// GUILD_MESSAGES | DIRECT_MESSAGES | MESSAGE_CONTENT
const INTENTS: u64 = (1 << 9) | (1 << 12) | (1 << 15);

type Res<T> = Result<T, Box<dyn Error>>;

fn show(m: &Value) {
    let author = m["author"]["username"].as_str().unwrap_or("?");
    let content = m["content"].as_str().unwrap_or("");
    println!("<{author}> {content}");
}

async fn history(http: &reqwest::Client, token: &str, channel: &str) -> Res<()> {
    let msgs: Value = http
        .get(format!("{API}/channels/{channel}/messages?limit=15"))
        .header("Authorization", format!("Bot {token}"))
        .send()
        .await?
        .json()
        .await?;
    if let Some(list) = msgs.as_array() {
        list.iter().rev().for_each(show);
    }
    Ok(())
}

async fn gateway(token: &str, channel: &str) -> Res<()> {
    let (ws, _) = connect_async(GATEWAY).await?;
    let (mut tx, mut rx) = ws.split();
    let mut seq: Option<u64> = None;
    let mut beat = time::interval(Duration::from_secs(3600));
    let mut ready = false;

    loop {
        tokio::select! {
            _ = beat.tick(), if ready => {
                tx.send(Message::text(json!({"op": 1, "d": seq}).to_string())).await?;
            }
            msg = rx.next() => {
                let Some(msg) = msg else { return Ok(()) };
                let Message::Text(text) = msg? else { continue };
                let v: Value = serde_json::from_str(text.as_str())?;
                if let Some(s) = v["s"].as_u64() { seq = Some(s); }
                match v["op"].as_u64() {
                    Some(10) => { // Hello
                        let ms = v["d"]["heartbeat_interval"].as_u64().unwrap_or(41250);
                        beat = time::interval(Duration::from_millis(ms));
                        ready = true;
                        let identify = json!({"op": 2, "d": {
                            "token": token,
                            "intents": INTENTS,
                            "properties": {"os": "linux", "browser": "femcord", "device": "femcord"}
                        }});
                        tx.send(Message::text(identify.to_string())).await?;
                    }
                    Some(1) => tx.send(Message::text(json!({"op": 1, "d": seq}).to_string())).await?,
                    Some(7) | Some(9) => return Ok(()), // reconnect / invalid session
                    Some(0) => match v["t"].as_str() {
                        Some("READY") => eprintln!("* połączono jako {}", v["d"]["user"]["username"].as_str().unwrap_or("?")),
                        Some("MESSAGE_CREATE") if v["d"]["channel_id"] == channel => show(&v["d"]),
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
    }
}

#[tokio::main]
async fn main() -> Res<()> {
    let token = env::var("DISCORD_TOKEN").map_err(|_| "ustaw DISCORD_TOKEN")?;
    let channel = env::args().nth(1).ok_or("użycie: femcord <channel_id>")?;

    let http = reqwest::Client::builder()
        .user_agent("DiscordBot (https://example.invalid, 0.1)")
        .build()?;

    if let Err(e) = history(&http, &token, &channel).await {
        eprintln!("! historia: {e}");
    }

    // stdin -> wysyłanie wiadomości
    let (h, t, c) = (http.clone(), token.clone(), channel.clone());
    tokio::spawn(async move {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if line.trim().is_empty() { continue; }
            let res = h
                .post(format!("{API}/channels/{c}/messages"))
                .header("Authorization", format!("Bot {t}"))
                .json(&json!({"content": line}))
                .send()
                .await;
            match res {
                Ok(r) if !r.status().is_success() => eprintln!("! wysyłanie: {}", r.status()),
                Err(e) => eprintln!("! wysyłanie: {e}"),
                _ => {}
            }
        }
        std::process::exit(0);
    });

    // gateway z automatycznym ponownym łączeniem
    loop {
        if let Err(e) = gateway(&token, &channel).await {
            eprintln!("! gateway: {e}");
        }
        time::sleep(Duration::from_secs(3)).await;
    }
}
