# femcord

A minimalist Discord client with a GUI, written in Rust ([egui](https://github.com/emilk/egui)).

## Features
- server list (with channel categories) and direct / group messages
- live messages via the gateway, history and "Load older"
- send, reply, edit and delete your own messages
- attachments: images are shown inline, other files as links
- unread channel markers
- login with email & password (incl. 2FA) or with a token
- token is remembered in `~/.config/femcord/token` (mode 0600); your password is never stored

Not implemented (yet): voice/video, reactions, markdown, avatars, threads and forums.

## Build
```
cargo run --release
```
No system libraries required (TLS via rustls).

## Logging in
- **Email & password** — supports two-factor codes. Discord frequently demands a
  captcha for this kind of login; femcord cannot solve it, so in that case it asks
  you to use a token instead.
- **Token** — paste it on the Token tab, or set `DISCORD_TOKEN`. For a bot, enter
  `Bot YOUR_TOKEN` (enable the *Message Content* intent).

## ⚠️ Warning
Using a user account in a third-party client violates the
[Discord Terms of Service](https://discord.com/terms) and may get the account
banned. Use at your own risk, and never share your token.

## License
MIT
