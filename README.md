<img src="docs/symbol.png" alt="" width="88" align="right">

# WyrmLink

Ein privates Netz für den Spieleabend. Einer startet das Spiel, die anderen spielen mit, als säßen alle im selben WLAN. Am Router muss niemand etwas öffnen, und Mitspieler erreichen nur das Spiel, nicht das Heimnetz. Das Relay betreibst du selbst. Gebaut in Rust für Windows, macOS und Linux.

![Eine laufende Runde: Adresse zum Kopieren, zwei verbundene Gäste, Übertragungsraten, Laufzeit und Verlust](docs/main.png)

> **Frühe Version zum Ausprobieren.** Einladung, App und Statistik laufen auf Linux in einem nachgebauten Netz. Es fehlen noch Tests zwischen echten Rechnern und eine unabhängige Sicherheitsprüfung. Was geprüft ist, steht in [docs/STATUS.md](docs/STATUS.md).

## Installieren

| System | Datei | So geht es |
| --- | --- | --- |
| Windows | [Setup](https://github.com/patimweb-labs/wyrmlink/releases/latest/download/WyrmLink-Windows-Setup.exe) | Öffnen und installieren. Beim ersten Mal „Weitere Informationen“ und „Trotzdem ausführen“ wählen |
| macOS | [Apple-Chip](https://github.com/patimweb-labs/wyrmlink/releases/latest/download/WyrmLink-macOS-Apple.dmg) · [Intel](https://github.com/patimweb-labs/wyrmlink/releases/latest/download/WyrmLink-macOS-Intel.dmg) | Öffnen und die App auf „Programme“ ziehen. Beim ersten Mal unter Systemeinstellungen → Datenschutz & Sicherheit erlauben |
| Linux | [Ubuntu, Debian](https://github.com/patimweb-labs/wyrmlink/releases/latest/download/WyrmLink-Linux.deb) · [Fedora](https://github.com/patimweb-labs/wyrmlink/releases/latest/download/WyrmLink-Linux.rpm) | Doppelklicken und installieren. Ab Ubuntu 24.04 |

**Updates** meldet die App selbst. Ein Klick auf „Jetzt aktualisieren“ lädt die neue Version, prüft ihre Signatur und installiert sie.

Windows und macOS fragen beim ersten Mal nach, weil die Pakete dort nicht angemeldet sind. Die Prüfsummen stehen beim [Release](https://github.com/patimweb-labs/wyrmlink/releases/latest). Du brauchst außerdem einen [eigenen Server](#eigener-server).

**Echtheit prüfen.** Jedes Release ab dieser Version hat signierte Prüfsummen und einen Herkunftsnachweis. Er zeigt, dass GitHub die Datei aus dem öffentlichen Quelltext gebaut hat:

```bash
gh attestation verify WyrmLink-Linux.deb --repo patimweb-labs/wyrmlink
```

`SHA256SUMS.sig` ist die Ed25519-Unterschrift unter `SHA256SUMS`, unser öffentlicher Schlüssel ist `5883bc724986f24d7be854b7773c9eb49357f4fa93dfe574d387fd03d01c4166`.

## Einladungen im Blick behalten

Mit dem aktuellen Server zeigt die App die Zahl der offenen Links und die Restzeit des neuesten Links. Erst nach der Bestätigung durch den Server kannst du ihn kopieren. Sobald ihn jemand einlöst, verschwindet er aus der Kopierfunktion. Pro Runde können bis zu 16 Einladungen gleichzeitig offen sein.

**Alle offenen Links sperren** macht sämtliche noch unbenutzten Links der Runde ungültig. Wer schon wartet, muss weiterhin einzeln zugelassen oder abgelehnt werden. Wer bereits mitspielt, bleibt verbunden. Ein neuer Link lässt ältere Einladungen gültig.

Bei einer Unterbrechung pausiert die Linkverwaltung. Nach dem Wiederverbinden fragt der Client die offenen Einladungen erneut ab. Ältere Server unterstützen nur die bisherige Einladungsfunktion. Für die Verwaltung muss der Reverse Proxy den Antwortheader `X-WyrmLink-Invitations` beim WebSocket-Upgrade durchlassen.

## So läuft ein Spieleabend

1. **Runde erstellen:** Spiel wählen, starten, Link kopieren. Jeder Link gilt für einen Freund und eine Stunde.
2. **Einladung öffnen:** Dein Freund fügt den Link in WyrmLink ein und sieht vorher, wer einlädt und welche Ports er erreicht.
3. **Hereinlassen:** Du bestätigst jeden Gast. Erst dann entsteht eine Verbindung.
4. **Spielen:** Alle geben die angezeigte Adresse im Spiel ein. Nach der gewählten Zeit endet die Runde von selbst.

| Start | Einladung |
| --- | --- |
| ![Zwei Schaltflächen: Runde erstellen und Einladung öffnen](docs/start.png) | ![Jörg lädt zu Valheim ein, mit Server und freigegebenen Ports](docs/einladung.png) |

## Sicher

![Gäste erreichen über das Relay nur den freigegebenen Port beim Gastgeber](docs/netz.svg)

- **Ende zu Ende verschlüsselt mit WireGuard.** Der Server leitet nur weiter. Er kann auch keine Schlüssel unbemerkt vertauschen, denn ein Teil steckt im Einladungslink, und den bekommt er nie zu sehen.
- **Prüfnummer gegen abgefangene Links.** Wer anklopft, sieht 16 Ziffern, und dieselben stehen beim Gastgeber neben der Anfrage. Lass sie dir vorlesen: Hat jemand anderes den Link benutzt, stimmen sie nicht überein.
- **Aufzeichnen lohnt nicht.** Der Schlüssel aus dem Link steckt in jeder Verbindung. Wer den Verkehr heute mitschneidet, kann ihn ohne den Link auch mit einem künftigen Quantencomputer nicht lesen.
- **Nur das Spiel ist erreichbar.** Andere Dienste, dein Heimnetz und die anderen Gäste bleiben gesperrt, auch für eine veränderte App.
- **Kein Dienst im Hintergrund.** Ein kleines Hilfsprogramm legt den Netzwerkadapter an, nachdem dein System dich gefragt hat, und verschwindet mit der Runde.
- **Spurlos beendet.** Nach dem Trennen und selbst nach einem Absturz sind Routen, Adapter und DNS wie vorher.

Der Betreiber des Servers sieht, wer wann mit welcher Internetadresse verbunden ist und wie viel übertragen wird. Runden liegen nur im Arbeitsspeicher.

## Alles im Blick

Übertragungsraten mit Spitzenwerten, Laufzeit, Schwankung und Paketverlust je Mitspieler, dazu Verlauf, übertragene Menge und eine Zusammenfassung am Ende. Gemessen wird im verschlüsselten Tunnel, also der ganze Weg bis zum anderen Rechner. Abgewiesene Pakete erscheinen mit Grund. Der kopierbare Bericht enthält keine Namen, Adressen oder Links.

Zwölf Sprachen, vier Designs, Tray und Autostart wie bei [Wyrmchime](https://github.com/patimweb-labs/wyrmchime):

![Dieselbe Runde in den Designs Königreich und Ödland](docs/designs.png)

## Eigener Server

Ein Container, ein UDP-Port am Router. Davor gehört ein Proxy mit HTTPS, etwa nginx, der WebSockets an Port 8096 weitergibt.

```bash
cp .env.example .env   # Kennwort eintragen
docker compose up -d --build
```

Mit dem Kennwort eröffnen Gastgeber Runden, Gäste brauchen nur ihren Link. Nach einem Neustart oder einem Wechsel des Servers gibst du das Kennwort erneut ein. Die App entfernt das alte Kennwort beim Laden einer gültigen Einstellungsdatei, sofern diese beschreibbar ist. Bis zur unabhängigen Prüfung bitte nur für Leute, denen du vertraust.

## Selbst bauen

Rust 1.100 (wird über `rust-toolchain.toml` gewählt). Das Netzskript braucht Linux, aber kein Root, und lässt das Netz des Rechners unberührt.

```bash
cargo build --release -p wyrmlink -p wyrmlink-dienst
cargo test --workspace --locked
tests/netz.sh
```

`wyrmlink-dienst` muss neben `wyrmlink` liegen, unter Windows zusätzlich `wintun.dll` von [wintun.net](https://www.wintun.net).

## Was noch kommt

1. **Signierte Pakete** ohne Rückfrage beim ersten Start.
2. **Direkte Verbindung** ohne Umweg über das Relay, wo es geht.
3. **Spieleabende auf echten Rechnern** mit bis zu acht Geräten.

## Mehr

[Stand und Prüfungen](docs/STATUS.md) · [Ziel](docs/PLAN.md) · [Technik und Sicherheitsgrenzen](ARCHITEKTUR.md)

Entwickelt auf Gitea, hier gespiegelt. Lizenz: GPL-3.0-only.
