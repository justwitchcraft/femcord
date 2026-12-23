mod api;

use api::{Channel, Cmd, Event, Guild, LoginResult, Message, User};
use eframe::egui::{self, Color32, RichText};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::mpsc::{channel, Receiver},
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

const PAGE: usize = 50;

struct Backend {
    cmd: UnboundedSender<Cmd>,
    ev: Receiver<Event>,
}

#[derive(PartialEq, Clone, Copy)]
enum LoginMode {
    Password,
    Token,
}

enum Act {
    Reply(Message),
    Edit(Message),
    Delete(String),
    Older(String),
}

struct App {
    rt: tokio::runtime::Runtime,
    backend: Option<Backend>,
    token_input: String,
    login_mode: LoginMode,
    email: String,
    password: String,
    mfa_ticket: Option<String>,
    mfa_code: String,
    login_busy: bool,
    login_rx: Option<Receiver<LoginResult>>,
    pending_token: Option<String>,
    login_msg: String,
    me: Option<User>,
    guilds: Vec<Guild>,
    gchannels: HashMap<String, Vec<Channel>>,
    requested: HashSet<String>,
    dms: Vec<Channel>,
    current: Option<(String, String)>,
    messages: HashMap<String, Vec<Message>>,
    loaded: HashSet<String>,
    no_more: HashSet<String>,
    unread: HashSet<String>,
    input: String,
    reply: Option<Message>,
    editing: Option<String>,
    hover: Option<String>,
    status: String,
}

fn token_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("femcord").join("token"))
}

fn save_token(t: &str) {
    if let Some(p) = token_path() {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        if std::fs::write(&p, t).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
}

fn author_color(id: &str) -> Color32 {
    let h = (id.parse::<u64>().unwrap_or(0) % 360) as f32 / 360.0;
    egui::ecolor::Hsva::new(h, 0.5, 0.85, 1.0).into()
}

fn fmt_time(ts: &str) -> String {
    ts.get(..16).unwrap_or(ts).replace('T', " ")
}

fn short(s: &str, n: usize) -> String {
    let one: String = s.chars().take(n).collect();
    let one = one.replace('\n', " ");
    if s.chars().count() > n { format!("{one}…") } else { one }
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("tokio runtime");
        let mut app = App {
            rt,
            backend: None,
            token_input: String::new(),
            login_mode: LoginMode::Password,
            email: String::new(),
            password: String::new(),
            mfa_ticket: None,
            mfa_code: String::new(),
            login_busy: false,
            login_rx: None,
            pending_token: None,
            login_msg: String::new(),
            me: None,
            guilds: vec![],
            gchannels: HashMap::new(),
            requested: HashSet::new(),
            dms: vec![],
            current: None,
            messages: HashMap::new(),
            loaded: HashSet::new(),
            no_more: HashSet::new(),
            unread: HashSet::new(),
            input: String::new(),
            reply: None,
            editing: None,
            hover: None,
            status: String::new(),
        };
        let saved = std::env::var("DISCORD_TOKEN").ok().or_else(|| {
            std::fs::read_to_string(token_path()?).ok()
        });
        if let Some(t) = saved.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            app.connect(t, &cc.egui_ctx);
        }
        app
    }

    fn connect(&mut self, token: String, ctx: &egui::Context) {
        let (etx, erx) = channel();
        let (ctx_tx, crx) = unbounded_channel();
        api::spawn(&self.rt, token.clone(), etx, ctx.clone(), crx);
        self.pending_token = Some(token);
        self.backend = Some(Backend { cmd: ctx_tx, ev: erx });
    }

    fn clear(&mut self) {
        self.backend = None;
        self.pending_token = None;
        self.me = None;
        self.guilds.clear();
        self.gchannels.clear();
        self.requested.clear();
        self.dms.clear();
        self.current = None;
        self.messages.clear();
        self.loaded.clear();
        self.no_more.clear();
        self.unread.clear();
        self.input.clear();
        self.reply = None;
        self.editing = None;
        self.status.clear();
    }

    fn logout(&mut self) {
        if let Some(p) = token_path() {
            let _ = std::fs::remove_file(p);
        }
        self.clear();
    }

    fn cmd(&self, c: Cmd) {
        if let Some(b) = &self.backend {
            let _ = b.cmd.send(c);
        }
    }

    fn open(&mut self, id: String, title: String) {
        self.unread.remove(&id);
        self.reply = None;
        self.editing = None;
        self.input.clear();
        if self.loaded.insert(id.clone()) {
            self.cmd(Cmd::LoadMessages { channel: id.clone(), before: None });
        }
        self.current = Some((id, title));
    }

    fn poll(&mut self) {
        let mut evs = vec![];
        if let Some(b) = &self.backend {
            while let Ok(e) = b.ev.try_recv() {
                evs.push(e);
            }
        }
        for e in evs {
            self.apply(e);
        }
    }

    fn apply(&mut self, e: Event) {
        match e {
            Event::LoggedIn(u) => {
                self.me = Some(u);
                if let Some(t) = self.pending_token.take() {
                    save_token(&t);
                }
            }
            Event::AuthFailed => {
                self.logout();
                self.login_msg = "Invalid token or the session has expired.".into();
            }
            Event::Guilds(g) => self.guilds = g,
            Event::Dms(d) => self.dms = d,
            Event::GuildChannels(id, ch) => {
                self.gchannels.insert(id, ch);
            }
            Event::Messages { channel, msgs, older } => {
                if msgs.len() < PAGE {
                    self.no_more.insert(channel.clone());
                }
                let list = self.messages.entry(channel).or_default();
                if older {
                    let mut all = msgs;
                    all.extend(std::mem::take(list));
                    *list = all;
                } else {
                    *list = msgs;
                }
            }
            Event::New(m) => {
                let cid = m.channel_id.clone();
                let is_current = self.current.as_ref().is_some_and(|(c, _)| *c == cid);
                if !is_current && self.me.as_ref().is_none_or(|me| me.id != m.author.id) {
                    self.unread.insert(cid.clone());
                }
                if let Some(list) = self.messages.get_mut(&cid) {
                    if !list.iter().any(|x| x.id == m.id) {
                        list.push(m);
                    }
                }
            }
            Event::Edited(v) => {
                let (cid, id) = (v["channel_id"].as_str().unwrap_or(""), v["id"].as_str().unwrap_or(""));
                if let Some(m) = self.messages.get_mut(cid).and_then(|l| l.iter_mut().find(|m| m.id == id)) {
                    if let Some(c) = v["content"].as_str() {
                        m.content = c.to_string();
                    }
                    if let Some(t) = v["edited_timestamp"].as_str() {
                        m.edited_timestamp = Some(t.to_string());
                    }
                }
            }
            Event::Deleted { channel, id } => {
                if let Some(l) = self.messages.get_mut(&channel) {
                    l.retain(|m| m.id != id);
                }
            }
            Event::Status(s) | Event::Error(s) => self.status = s,
        }
    }

    fn start_login(&mut self, ctx: &egui::Context, mfa: bool) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let (email, password) = (self.email.clone(), self.password.clone());
        let (ticket, code) = (self.mfa_ticket.clone().unwrap_or_default(), self.mfa_code.trim().to_string());
        self.rt.spawn(async move {
            let r = if mfa { api::login_mfa(ticket, code).await } else { api::login(email, password).await };
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.login_rx = Some(rx);
        self.login_busy = true;
        self.login_msg.clear();
    }

    fn poll_login(&mut self, ctx: &egui::Context) {
        let Some(r) = self.login_rx.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        self.login_rx = None;
        self.login_busy = false;
        match r {
            LoginResult::Token(t) => {
                self.password.clear();
                self.mfa_ticket = None;
                self.mfa_code.clear();
                self.connect(t, ctx);
            }
            LoginResult::Mfa { ticket } => self.mfa_ticket = Some(ticket),
            LoginResult::Captcha => {
                self.login_msg = "Discord requires a captcha for this login. Use the Token tab instead.".into();
            }
            LoginResult::Error(e) => self.login_msg = e,
        }
    }

    fn login_ui(&mut self, ctx: &egui::Context) {
        let mut submit_token = None;
        let mut start: Option<bool> = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() / 4.0);
                ui.heading("femcord");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 190.0).max(0.0) / 2.0);
                    ui.selectable_value(&mut self.login_mode, LoginMode::Password, "Email & password");
                    ui.selectable_value(&mut self.login_mode, LoginMode::Token, "Token");
                });
                ui.add_space(8.0);
                match self.login_mode {
                    LoginMode::Token => {
                        ui.weak("Paste your token (for a bot: \"Bot TOKEN\")");
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.token_input)
                                .password(true)
                                .desired_width(360.0)
                                .hint_text("token"),
                        );
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("Log in").clicked() || enter {
                            let t = self.token_input.trim().trim_matches('"').to_string();
                            if !t.is_empty() {
                                submit_token = Some(t);
                            }
                        }
                    }
                    LoginMode::Password if self.mfa_ticket.is_some() => {
                        ui.weak("Two-factor authentication: enter the code from your app");
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.mfa_code)
                                .desired_width(360.0)
                                .hint_text("123456"),
                        );
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (ui.add_enabled(!self.login_busy, egui::Button::new("Verify")).clicked() || enter)
                            && !self.login_busy
                            && !self.mfa_code.trim().is_empty()
                        {
                            start = Some(true);
                        }
                        if ui.small_button("back").clicked() {
                            self.mfa_ticket = None;
                            self.mfa_code.clear();
                        }
                    }
                    LoginMode::Password => {
                        ui.add(egui::TextEdit::singleline(&mut self.email).desired_width(360.0).hint_text("email"));
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.password)
                                .password(true)
                                .desired_width(360.0)
                                .hint_text("password"),
                        );
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (ui.add_enabled(!self.login_busy, egui::Button::new("Log in")).clicked() || enter)
                            && !self.login_busy
                            && !self.email.trim().is_empty()
                            && !self.password.is_empty()
                        {
                            start = Some(false);
                        }
                    }
                }
                if self.login_busy {
                    ui.spinner();
                }
                if !self.login_msg.is_empty() {
                    ui.colored_label(Color32::LIGHT_RED, &self.login_msg);
                }
            });
        });
        if let Some(mfa) = start {
            self.start_login(ctx, mfa);
        }
        if let Some(t) = submit_token {
            self.token_input.clear();
            self.login_msg.clear();
            self.connect(t, ctx);
        }
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        let mut pick: Option<(String, String)> = None;
        let mut want: Vec<String> = vec![];
        let mut logout = false;
        let cur = self.current.as_ref().map(|(c, _)| c.as_str());

        egui::SidePanel::left("side").default_width(230.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(me) = &self.me {
                    ui.strong(me.name());
                }
                if ui.small_button("log out").clicked() {
                    logout = true;
                }
            });
            if !self.status.is_empty() {
                ui.label(RichText::new(&self.status).small().weak());
            }
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                egui::CollapsingHeader::new("Direct messages").default_open(true).show(ui, |ui| {
                    for c in &self.dms {
                        let t = c.title();
                        let mut text = RichText::new(&t);
                        if self.unread.contains(&c.id) {
                            text = text.strong();
                        }
                        if ui.selectable_label(cur == Some(c.id.as_str()), text).clicked() {
                            pick = Some((c.id.clone(), t));
                        }
                    }
                });
                for g in &self.guilds {
                    egui::CollapsingHeader::new(&g.name).id_salt(&g.id).show(ui, |ui| {
                        let Some(chs) = self.gchannels.get(&g.id) else {
                            ui.weak("loading…");
                            if !self.requested.contains(&g.id) {
                                want.push(g.id.clone());
                            }
                            return;
                        };
                        let cats: HashMap<&str, &Channel> =
                            chs.iter().filter(|c| c.kind == 4).map(|c| (c.id.as_str(), c)).collect();
                        let mut texts: Vec<&Channel> = chs.iter().filter(|c| matches!(c.kind, 0 | 5)).collect();
                        texts.sort_by_key(|c| {
                            let cp = c
                                .parent_id
                                .as_deref()
                                .and_then(|p| cats.get(p))
                                .map(|p| p.position as i64)
                                .unwrap_or(-1);
                            (cp, c.parent_id.clone(), c.position, c.id.len(), c.id.clone())
                        });
                        let mut last: Option<&Option<String>> = None;
                        for c in texts {
                            if last != Some(&c.parent_id) {
                                last = Some(&c.parent_id);
                                if let Some(cat) = c.parent_id.as_deref().and_then(|p| cats.get(p)) {
                                    ui.label(RichText::new(cat.name.clone().unwrap_or_default().to_uppercase()).small().weak());
                                }
                            }
                            let name = c.name.clone().unwrap_or_default();
                            let mut text = RichText::new(format!("# {name}"));
                            if self.unread.contains(&c.id) {
                                text = text.strong();
                            }
                            if ui.selectable_label(cur == Some(c.id.as_str()), text).clicked() {
                                pick = Some((c.id.clone(), format!("{} — #{name}", g.name)));
                            }
                        }
                    });
                }
            });
        });

        for id in want {
            if self.requested.insert(id.clone()) {
                self.cmd(Cmd::LoadGuildChannels(id));
            }
        }
        if let Some((id, t)) = pick {
            self.open(id, t);
        }
        if logout {
            self.logout();
        }
    }

    fn chat(&mut self, ctx: &egui::Context) {
        let Some((cid, title)) = self.current.clone() else {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.centered_and_justified(|ui| ui.weak("Pick a channel from the list on the left"));
            });
            return;
        };

        let mut send: Option<String> = None;
        let mut cancel = false;
        egui::TopBottomPanel::bottom("input").show(ctx, |ui| {
            ui.add_space(4.0);
            if let Some(r) = &self.reply {
                ui.horizontal(|ui| {
                    ui.weak(format!("replying to {}", r.author.name()));
                    cancel |= ui.small_button("cancel").clicked();
                });
            } else if self.editing.is_some() {
                ui.horizontal(|ui| {
                    ui.weak("editing message");
                    cancel |= ui.small_button("cancel").clicked();
                });
            }
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .desired_width(f32::INFINITY)
                    .hint_text("write a message…"),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let t = self.input.trim().to_string();
                if !t.is_empty() {
                    send = Some(t);
                }
                self.input.clear();
                r.request_focus();
            }
            ui.add_space(4.0);
        });

        let mut act: Option<Act> = None;
        let mut new_hover: Option<String> = None;
        let my_id = self.me.as_ref().map(|m| m.id.clone()).unwrap_or_default();

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.strong(&title);
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(&cid)
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let Some(msgs) = self.messages.get(&cid) else {
                        ui.weak("loading…");
                        return;
                    };
                    if msgs.len() >= PAGE && !self.no_more.contains(&cid) {
                        if let Some(first) = msgs.first() {
                            if ui.button("Load older").clicked() {
                                act = Some(Act::Older(first.id.clone()));
                            }
                        }
                    }
                    for m in msgs {
                        let hovered = self.hover.as_deref() == Some(m.id.as_str());
                        let r = ui.vertical(|ui| {
                            ui.add_space(4.0);
                            if let Some(rm) = &m.referenced_message {
                                ui.label(
                                    RichText::new(format!("↳ {}: {}", rm.author.name(), short(&rm.content, 80)))
                                        .small()
                                        .weak(),
                                );
                            }
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(m.author.name()).strong().color(author_color(&m.author.id)));
                                ui.label(RichText::new(fmt_time(&m.timestamp)).small().weak());
                                if m.edited_timestamp.is_some() {
                                    ui.label(RichText::new("(edited)").small().weak());
                                }
                                if hovered {
                                    if ui.small_button("reply").clicked() {
                                        act = Some(Act::Reply(m.clone()));
                                    }
                                    if m.author.id == my_id {
                                        if ui.small_button("edit").clicked() {
                                            act = Some(Act::Edit(m.clone()));
                                        }
                                        if ui.small_button("delete").clicked() {
                                            act = Some(Act::Delete(m.id.clone()));
                                        }
                                    }
                                }
                            });
                            if !m.content.is_empty() {
                                ui.add(egui::Label::new(&m.content).wrap().selectable(true));
                            }
                            for a in &m.attachments {
                                if a.content_type.as_deref().is_some_and(|t| t.starts_with("image/")) {
                                    ui.add(egui::Image::new(a.url.as_str()).max_width(360.0).max_height(300.0));
                                }
                                ui.hyperlink_to(&a.filename, &a.url);
                            }
                        });
                        if ui.rect_contains_pointer(r.response.rect) {
                            new_hover = Some(m.id.clone());
                        }
                    }
                });
        });
        self.hover = new_hover;

        if cancel {
            self.reply = None;
            if self.editing.take().is_some() {
                self.input.clear();
            }
        }
        if let Some(text) = send {
            if let Some(id) = self.editing.take() {
                self.cmd(Cmd::Edit { channel: cid.clone(), id, content: text });
            } else {
                let reply_to = self.reply.take().map(|m| m.id);
                self.cmd(Cmd::Send { channel: cid.clone(), content: text, reply_to });
            }
        }
        match act {
            Some(Act::Reply(m)) => {
                self.editing = None;
                self.reply = Some(m);
            }
            Some(Act::Edit(m)) => {
                self.reply = None;
                self.input = m.content.clone();
                self.editing = Some(m.id);
            }
            Some(Act::Delete(id)) => self.cmd(Cmd::Delete { channel: cid.clone(), id }),
            Some(Act::Older(before)) => self.cmd(Cmd::LoadMessages { channel: cid, before: Some(before) }),
            None => {}
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.poll_login(ctx);
        if self.backend.is_none() {
            self.login_ui(ctx);
            return;
        }
        self.sidebar(ctx);
        self.chat(ctx);
    }
}

#[allow(deprecated)]
fn main() -> eframe::Result {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([960.0, 640.0]).with_title("femcord"),
        ..Default::default()
    };
    eframe::run_native(
        "femcord",
        opts,
        Box::new(|cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            Ok(Box::new(App::new(cc)))
        }),
    )
}
