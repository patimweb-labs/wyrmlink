<img src="docs/symbol.png" alt="" width="88" align="right">

# WyrmLink

Ein privates Netz für den Spieleabend. Einer startet das Spiel, die anderen spielen mit, als säßen alle im selben WLAN. Am Router muss niemand etwas öffnen, und Mitspieler erreichen nur das Spiel, nicht das Heimnetz. Das Relay betreibst du selbst. Gebaut in Rust für Windows, macOS und Linux.

![Gäste erreichen über das Relay nur den freigegebenen Port beim Gastgeber](docs/netz.svg)

> **In Arbeit, noch nicht zum Spielen gedacht.** Der Tunnel läuft in einem nachgebauten Netz auf Linux. Einladungen, die App mit Fenster, fertige Downloads und eine unabhängige Sicherheitsprüfung fehlen noch. Was geprüft ist, steht in [docs/STATUS.md](docs/STATUS.md).

## Was schon geht

- **Verschlüsselt mit WireGuard:** Das Relay leitet nur weiter und kann nicht mitlesen. Ein Mitschnitt dort enthielt den Testtext nicht.
- **Nur das Spiel ist erreichbar:** Der Gastgeber gibt einzelne Ports frei. Andere Dienste, das Heimnetz und die anderen Gäste bleiben gesperrt, auch für eine veränderte App.
- **Spurlos beendet:** Nach dem Trennen und selbst nach einem Absturz sind Routen, Adapter und DNS wie vorher.
- **Verträgt sich mit anderen VPNs:** Ein Konflikt der Adressen wird erkannt, bevor sich etwas ändert.

| Gemessen im nachgebauten Netz | Ergebnis |
| --- | --- |
| UDP wie in einem Spiel, 60 Pakete je Sekunde | 300 von 300 kamen zurück |
| Zusätzlicher Weg über das Relay | 0,8 ms im Mittel (Median) |
| TCP | 3 MB unverändert |

Alles lief auf einem Rechner. Zwischen echten Anschlüssen kommt die Laufzeit der Leitung dazu.

## Was noch kommt

1. **Einladungen:** Der Gastgeber erstellt eine Runde und verschickt pro Freund einen Link. Beitreten geht erst, wenn er zustimmt.
2. **App:** mit denselben zwölf Sprachen, vier Designs, Tray und Autostart wie [Wyrmchime](https://github.com/patimweb-labs/wyrmchime).
3. **Direkte Verbindung** ohne Umweg über das Relay, wo es geht.
4. **Fertige Downloads** für Windows, macOS und Linux.

## Ausprobieren

Rust 1.100 (wird über `rust-toolchain.toml` gewählt) und Linux. Das Skript baut Gastgeber, Gast und Relay als getrennte Netze nach. Es braucht kein Root und lässt das Netz des Rechners unberührt.

```bash
cargo test --workspace --locked
tests/netz.sh
```

Das Relay gehört noch nicht ins Internet, denn seine Berechtigungen sind bisher feste Testwerte ohne Ablauf.

## Mehr

[Stand und Prüfungen](docs/STATUS.md) · [Ziel](docs/PLAN.md) · [Technik und Sicherheitsgrenzen](ARCHITEKTUR.md)

Entwickelt auf Gitea, hier gespiegelt. Lizenz: GPL-3.0-only.
