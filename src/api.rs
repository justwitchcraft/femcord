//! Discord REST + gateway. Runs in the background (tokio) and sends `Event`s to the UI.

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{sync::mpsc::Sender, time::Duration};
use tokio::{sync::mpsc::UnboundedReceiver, time};
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMsg};

const API: &str = "https://discord.com/api/v9";
const GATEWAY: &str = "wss://gateway.discord.gg/?v=9&encoding=json";
// GUILD_MESSAGES | DIRECT_MESSAGES | MESSAGE_CONTENT (bots only)
const BOT_INTENTS: u64 = (1 << 9) | (1 << 12) | (1 << 15);

#[derive(Deserialize, Clone, Debug)]
pub struct User {
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
}

impl User {
    pub fn name(&self) -> &str {
        self.global_name.as_deref().filter(|s| !s.is_empty()).unwrap_or(&self.username)
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct Guild {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Channel {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub position: i32,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub recipients: Vec<User>,
    #[serde(default)]
    pub last_message_id: Option<String>,
}

impl Channel {
    pub fn title(&self) -> String {
        match (&self.name, self.kind) {
            (Some(n), 1 | 3) if !n.is_empty() => n.clone(),
            (Some(n), _) if self.recipients.is_empty() => n.clone(),
            _ => self.recipients.iter().map(|u| u.name()).collect::<Vec<_>>().join(", "),
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct Attachment {
    pub filename: String,
    pub url: String,
    #[serde(default)]
    pub content_type: Option<String>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Message {
    pub id: String,
    pub channel_id: String,
    pub author: User,
    #[serde(default)]
    pub content: String,
    pub timestamp: String,
    #[serde(default)]
    pub edited_timestamp: Option<String>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub referenced_message: Option<Box<Message>>,
}

pub enum Event {
    LoggedIn(User),
    AuthFailed,
    Guilds(Vec<Guild>),
    Dms(Vec<Channel>),
    GuildChannels(String, Vec<Channel>),
    Messages { channel: String, msgs: Vec<Message>, older: bool },
    New(Message),
    Edited(Value),
    Deleted { channel: String, id: String },
    Status(String),
    Error(String),
}

pub enum Cmd {
    LoadGuildChannels(String),
    LoadMessages { channel: String, before: Option<String> },
    Send { channel: String, content: String, reply_to: Option<String> },
    Edit { channel: String, id: String, content: String },
    Delete { channel: String, id: String },
}

#[derive(Clone)]
struct Ui {
    tx: Sender<Event>,
    ctx: eframe::egui::Context,
}

impl Ui {
    /// Returns false when the UI is gone (e.g. after logout).
    fn emit(&self, e: Event) -> bool {
        let ok = self.tx.send(e).is_ok();
        self.ctx.request_repaint();
        ok
    }
}

#[derive(Clone)]
struct Api {
    http: reqwest::Client,
    auth: String,
}

impl Api {
    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value, (u16, String)> {
        let mut req = self.http.request(method, format!("{API}{path}")).header("Authorization", &self.auth);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let r = req.send().await.map_err(|e| (0, e.to_string()))?;
        let st = r.status();
        if st.as_u16() == 429 {
            return Err((429, "rate limited — try again in a moment".into()));
        }
        if !st.is_success() {
            let body: Value = r.json().await.unwrap_or(Value::Null);
            let detail = find_message(&body).map(|m| format!(" — {m}")).unwrap_or_default();
            return Err((st.as_u16(), format!("{path}: {st}{detail}")));
        }
        let text = r.text().await.map_err(|e| (0, e.to_string()))?;
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, (u16, String)> {
        let v = self.call(reqwest::Method::GET, path, None).await?;
        serde_json::from_value(v).map_err(|e| (0, format!("{path}: {e}")))
    }
}

pub fn spawn(
    rt: &tokio::runtime::Runtime,
    token: String,
    tx: Sender<Event>,
    ctx: eframe::egui::Context,
    mut cmds: UnboundedReceiver<Cmd>,
) {
    let ui = Ui { tx, ctx };
    let api = Api {
        http: reqwest::Client::builder().user_agent("femcord/0.3").build().expect("http client"),
        auth: token.clone(),
    };

    rt.spawn(async move {
        let me: User = match api.get("/users/@me").await {
            Ok(u) => u,
            Err((401 | 403, _)) => {
                ui.emit(Event::AuthFailed);
                return;
            }
            Err((_, e)) => {
                ui.emit(Event::Error(e));
                return;
            }
        };
        ui.emit(Event::LoggedIn(me));

        match api.get::<Vec<Guild>>("/users/@me/guilds").await {
            Ok(g) => ui.emit(Event::Guilds(g)),
            Err((_, e)) => ui.emit(Event::Error(e)),
        };
        match api.get::<Vec<Channel>>("/users/@me/channels").await {
            Ok(mut d) => {
                d.sort_by_key(|c| std::cmp::Reverse(c.last_message_id.as_deref().and_then(|s| s.parse::<u64>().ok())));
                ui.emit(Event::Dms(d))
            }
            Err((_, e)) => ui.emit(Event::Error(e)),
        };

        tokio::spawn(gateway(token, ui.clone()));

        while let Some(cmd) = cmds.recv().await {
            let (api, ui) = (api.clone(), ui.clone());
            tokio::spawn(async move {
                if let Err((_, e)) = handle(&api, &ui, cmd).await {
                    ui.emit(Event::Error(e));
                }
            });
        }
    });
}

async fn handle(api: &Api, ui: &Ui, cmd: Cmd) -> Result<(), (u16, String)> {
    use reqwest::Method as M;
    match cmd {
        Cmd::LoadGuildChannels(id) => {
            let ch: Vec<Channel> = api.get(&format!("/guilds/{id}/channels")).await?;
            ui.emit(Event::GuildChannels(id, ch));
        }
        Cmd::LoadMessages { channel, before } => {
            let mut path = format!("/channels/{channel}/messages?limit=50");
            if let Some(b) = &before {
                path.push_str(&format!("&before={b}"));
            }
            let mut msgs: Vec<Message> = api.get(&path).await?;
            msgs.reverse();
            ui.emit(Event::Messages { channel, msgs, older: before.is_some() });
        }
        Cmd::Send { channel, content, reply_to } => {
            let mut body = json!({ "content": content });
            if let Some(r) = reply_to {
                body["message_reference"] = json!({ "message_id": r });
            }
            api.call(M::POST, &format!("/channels/{channel}/messages"), Some(body)).await?;
        }
        Cmd::Edit { channel, id, content } => {
            api.call(M::PATCH, &format!("/channels/{channel}/messages/{id}"), Some(json!({ "content": content }))).await?;
        }
        Cmd::Delete { channel, id } => {
            api.call(M::DELETE, &format!("/channels/{channel}/messages/{id}"), None).await?;
        }
    }
    Ok(())
}

async fn gateway(token: String, ui: Ui) {
    loop {
        match session(&token, &ui).await {
            Ok(Stop::AuthFailed) => {
                ui.emit(Event::AuthFailed);
                return;
            }
            Ok(Stop::UiGone) => return,
            Ok(Stop::Reconnect) => {}
            Err(e) => {
                if !ui.emit(Event::Status(format!("gateway: {e} — retrying…"))) {
                    return;
                }
            }
        }
        time::sleep(Duration::from_secs(3)).await;
    }
}

enum Stop {
    Reconnect,
    AuthFailed,
    UiGone,
}

async fn session(token: &str, ui: &Ui) -> Result<Stop, Box<dyn std::error::Error>> {
    let (ws, _) = connect_async(GATEWAY).await?;
    let (mut tx, mut rx) = ws.split();
    let mut seq: Option<u64> = None;
    let mut beat = time::interval(Duration::from_secs(3600));
    let mut hello = false;

    loop {
        tokio::select! {
            _ = beat.tick(), if hello => {
                tx.send(WsMsg::text(json!({"op": 1, "d": seq}).to_string())).await?;
            }
            msg = rx.next() => {
                let Some(msg) = msg else { return Ok(Stop::Reconnect) };
                let text = match msg? {
                    WsMsg::Text(t) => t,
                    WsMsg::Close(Some(f)) => {
                        return Ok(if u16::from(f.code) == 4004 { Stop::AuthFailed } else { Stop::Reconnect });
                    }
                    WsMsg::Close(None) => return Ok(Stop::Reconnect),
                    _ => continue,
                };
                let v: Value = serde_json::from_str(text.as_str())?;
                if let Some(s) = v["s"].as_u64() { seq = Some(s); }
                match v["op"].as_u64() {
                    Some(10) => {
                        let ms = v["d"]["heartbeat_interval"].as_u64().unwrap_or(41250);
                        beat = time::interval(Duration::from_millis(ms));
                        hello = true;
                        let mut d = json!({
                            "token": token.strip_prefix("Bot ").unwrap_or(token),
                            "properties": {"os": "linux", "browser": "femcord", "device": "femcord"},
                        });
                        if token.starts_with("Bot ") { d["intents"] = json!(BOT_INTENTS); }
                        tx.send(WsMsg::text(json!({"op": 2, "d": d}).to_string())).await?;
                    }
                    Some(1) => tx.send(WsMsg::text(json!({"op": 1, "d": seq}).to_string())).await?,
                    Some(7) | Some(9) => return Ok(Stop::Reconnect),
                    Some(0) => {
                        let d = v["d"].clone();
                        let alive = match v["t"].as_str() {
                            Some("READY") => ui.emit(Event::Status("connected".into())),
                            Some("MESSAGE_CREATE") => match serde_json::from_value::<Message>(d) {
                                Ok(m) => ui.emit(Event::New(m)),
                                Err(_) => true,
                            },
                            Some("MESSAGE_UPDATE") => ui.emit(Event::Edited(d)),
                            Some("MESSAGE_DELETE") => ui.emit(Event::Deleted {
                                channel: d["channel_id"].as_str().unwrap_or_default().into(),
                                id: d["id"].as_str().unwrap_or_default().into(),
                            }),
                            _ => true,
                        };
                        if !alive { return Ok(Stop::UiGone); }
                    }
                    _ => {}
                }
            }
        }
    }
}

// ---------- Email / password login ----------

pub enum LoginResult {
    Token(String),
    Mfa { ticket: String },
    Captcha,
    Error(String),
}

fn find_message(v: &Value) -> Option<String> {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(s)) = m.get("message") {
                return Some(s.clone());
            }
            m.values().find_map(find_message)
        }
        Value::Array(a) => a.iter().find_map(find_message),
        _ => None,
    }
}

async fn auth_request(path: &str, body: Value) -> LoginResult {
    let http = match reqwest::Client::builder().user_agent("femcord/0.3").build() {
        Ok(h) => h,
        Err(e) => return LoginResult::Error(e.to_string()),
    };
    let r = match http.post(format!("{API}{path}")).json(&body).send().await {
        Ok(r) => r,
        Err(e) => return LoginResult::Error(e.to_string()),
    };
    let status = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if v.get("captcha_key").is_some() {
        return LoginResult::Captcha;
    }
    if let Some(t) = v["token"].as_str() {
        return LoginResult::Token(t.to_string());
    }
    if v["mfa"].as_bool() == Some(true) {
        if let Some(t) = v["ticket"].as_str() {
            return LoginResult::Mfa { ticket: t.to_string() };
        }
    }
    LoginResult::Error(find_message(&v).unwrap_or_else(|| format!("login failed ({status})")))
}

pub async fn login(email: String, password: String) -> LoginResult {
    auth_request(
        "/auth/login",
        json!({ "login": email, "password": password, "undelete": false, "login_source": null, "gift_code_sku_id": null }),
    )
    .await
}

pub async fn login_mfa(ticket: String, code: String) -> LoginResult {
    auth_request(
        "/auth/mfa/totp",
        json!({ "code": code, "ticket": ticket, "login_source": null, "gift_code_sku_id": null }),
    )
    .await
}
