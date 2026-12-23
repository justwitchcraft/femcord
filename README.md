# femcord

Minimalistyczny klient Discorda z GUI, napisany w Rust ([egui](https://github.com/emilk/egui)).

## Funkcje
- lista serwerów (z kategoriami kanałów) i wiadomości prywatne / grupowe
- wiadomości na żywo przez gateway, historia i „Wczytaj starsze”
- wysyłanie, odpowiadanie, edytowanie i usuwanie własnych wiadomości
- załączniki: obrazki wyświetlane w oknie, reszta jako linki
- oznaczanie nieprzeczytanych kanałów
- token zapamiętywany w `~/.config/femcord/token` (uprawnienia 0600)

Nie ma (jeszcze): głosu/wideo, reakcji, markdownu, awatarów, wątków i for.

## Budowanie
```
cargo run --release
```
Nie wymaga bibliotek systemowych (TLS przez rustls).

## Logowanie
Przy pierwszym uruchomieniu wklej token. Możesz też podać go w `DISCORD_TOKEN`.
Token bota wpisz jako `Bot TWÓJ_TOKEN` (włącz intent *Message Content*).

## ⚠️ Uwaga
Logowanie tokenem konta użytkownika w niestandardowym kkliencie jest niezgodne
z [regulaminem Discorda](https://discord.com/terms) i może skutkować zablokowaniem konta.
Używasz na własne ryzyko. Nigdy nie udostępniaj swojego tokena.

## Licencja
MIT
