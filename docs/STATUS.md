# Stand

Stand 30.12.2026, Version 0.3.1. Das erste Release dient dem Ausprobieren, nichts davon ist unabhängig geprüft.

## 0.3.1

Schließt die Schwachstelle RUSTSEC-2026-0740 in der Bibliothek zbus (Linux). Verhalten und Protokoll sind wie in 0.3.0.

## Sicherheit in 0.3.0

- **Prüfnummer:** 16 Ziffern aus HMAC-SHA256 über das Geheimnis im Link und den öffentlichen Schlüssel des Gasts. Gast und Gastgeber rechnen sie selbst aus, der Server ist nicht beteiligt. Am Protokoll ändert sich nichts. Sieht nur eine Seite die Nummer, hat die andere noch 0.2.0. Der Vergleich ist freiwillig, die App erzwingt ihn nicht.
- **Releases:** signierte Prüfsummen, Herkunftsnachweis von GitHub, alle fremden Aktionen auf einen festen Commit gesetzt.
- Geprüft auf Linux mit `cargo test --workspace --locked`, darunter eine ganze Runde, in der beide Seiten dieselbe Nummer sehen. `tests/netz.sh` lief für 0.3.0 nicht noch einmal.
- **Offen:** unabhängige Prüfung, formaler Nachweis, Apple- und Microsoft-Signatur.

## Einladungen und Wiederverbindung

Der Host handelt die Linkverwaltung beim WebSocket-Upgrade aus. Nur der Host darf offene Links anlegen, auflisten und gesammelt widerrufen. Der Server meldet Nummern und Restlaufzeiten. Das Geheimnis bleibt beim Client. Die ursprüngliche Nachricht `Invite` bleibt für ältere Clients erhalten.

Linux-Prüfung mit `cargo test --workspace --locked` und `tests/netz.sh` in isolierten Netzen. Getestet wurden 16 offene Links, eine weitere Anforderung, Widerruf während einer Runde, Ablauf, Einmalnutzung und erneute Synchronisierung. Der Netztest erhielt 300 von 300 UDP-Paketen sowie 120 von 120 nach Einladung zurück, zweimal 3 MB über TCP. DNS und Routing blieben nach dem Test unverändert. Tests mit einem echten Spiel und über zwei Internetanschlüsse stehen aus.

## L0 · Risiken zuerst: auf Linux erledigt, Windows und macOS offen

| Punkt | Ergebnis |
| --- | --- |
| Rust-Workspace | `core`, `tunnel`, `platform`, `relay` und `node` (Testclient ohne Fenster), seit L2 auch `server`, `client`, `helper` und `desktop`. |
| CI | `.github/workflows/pruefen.yml` für Windows, macOS und Linux. Läuft auf GitHub, sobald der Spiegel aus Gitea eingerichtet ist. |
| Adapter anlegen und entfernen | Linux: bestanden, auch nach `kill -9`. Windows und macOS: `platform` übersetzt ohne Warnung, Verhalten ungeprüft. |
| Abbruch nach halber Einrichtung | Linux: Adapter angelegt, zweite Route scheitert, danach ist alles wie vorher. |
| Unprivilegierter Server | Abbild gebaut, läuft als Benutzer 10001, nur lesbar und ohne Rechte. `compose.yaml` selbst ist hier nicht gestartet worden, weil Docker Compose fehlt. |

## L1 · Spielbarer Durchstich: auf Linux erledigt

`tests/netz.sh` baut Gastgeber, Gast und Relay als drei getrennte Netze auf einem Rechner nach. Das Netz des Rechners selbst bleibt unberührt, das Skript vergleicht es vorher und nachher.

| Prüfung | Ergebnis |
| --- | --- |
| UDP-Testspiel, 60 Pakete je Sekunde | 300 von 300 zurück |
| TCP-Echo | 3 MB unverändert zurück |
| Umlauf über das Relay | Median 0,8 ms, p95 1,0 ms. Virtuelle Leitungen und Entwicklungsbuild: kein Ersatz für eine Messung zwischen echten Rechnern. |
| Fremder Schlüssel mit gültiger Berechtigung | kein Verkehr |
| Anderer Port, Heimnetz des Gastgebers | gesperrt |
| Mitschnitt am Relay | 15 MB, Testtext kommt nicht vor |
| Routen, Adapter, Regeln und DNS nach Trennung und Absturz | identisch |
| Adresskonflikt mit anderem VPN | wird vor jeder Änderung erkannt und erklärt |
| Geheimnisse in Protokollen | keine |

Die Tests in `crates/tunnel` prüfen zusätzlich einen Gast mit veränderter App: Falsche Quelladresse, Fragmente und fremde Ziele scheitern am Filter des Gastgebers, Pakete von Gast zu Gast am Relay. Das ersetzt die Abnahme von L3 nicht.

## L2 · Echte Einladung: auf Linux im nachgebauten Netz erledigt

Ein Serverprogramm (`crates/server`) mit Einladungen und Relay, `crates/client` für den Ablauf, `crates/helper` als Hilfsprogramm mit Rechten, `crates/desktop` als App.

| Prüfung | Ergebnis |
| --- | --- |
| Zwei lösen denselben Link gleichzeitig ein | genau einer kommt durch |
| Link nur ansehen, beliebig oft | bleibt gültig |
| Abgelaufener oder benutzter Link | abgewiesen |
| Ohne Bestätigung des Gastgebers | kein Verkehr, kein Adapter beim Gast |
| Gast gibt sich als Gastgeber aus | Server trennt ihn |
| Server vertauscht Schlüssel | kein Handshake, weil der Teil aus dem Link fehlt |
| Entfernen eines Gastes | unter 1 s, auch wenn der Server gerade nicht erreichbar ist |
| Kurze Unterbrechung zum Server | Runde läuft weiter |
| Server bleibt weg | beide Seiten enden nach 30 s, Adapter weg |
| 1000 falsche Versuche von verschiedenen Adressen | Gäste kommen trotzdem hinein, Kennwortraten bleibt gebremst |
| App abgestürzt (`kill -9`) | Hilfsprogramm bemerkt es und räumt auf |
| Drei echte App-Fenster mit spielähnlichem Verkehr | Werte auf beiden Seiten stimmen überein |

Statistik: Jede Sekunde ein Prüfpaket von 28 Byte im Tunnel, das nie den Adapter erreicht. Höchstens vier Antworten je Sekunde.

Nur übersetzt, noch nicht auf echten Rechnern ausprobiert: Rechteabfrage unter Linux (`pkexec`, danach gibt das Hilfsprogramm die Rechte ab), Windows (`runas`, benannte Pipe mit Prüfung der Prozessnummer) und macOS (`osascript`, Unix-Socket mit Prüfung des Benutzers).

## Befehle

```sh
cargo fmt --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
tests/netz.sh                      # Linux, ohne Root
podman build -t wyrmlink-server:local .
```

`cargo test -p wyrmlink-platform -- --ignored` verändert das Netz wirklich und gehört nur in eine virtuelle Maschine.

## Entscheidungen

**WireGuard: BoringTun 0.7.1** (Cloudflare, BSD-3-Clause, Mai 2026). Läuft ohne Kernelmodul und gibt fertige Pakete heraus, die sich über jeden Weg schicken lassen. `defguard_boringtun` ist der aktivere Ableger und der Ausweichweg. Offen: Interoperabilität mit dem offiziellen WireGuard, `wg` ist hier nicht installiert.

**Lebenszyklus.** Adapter und Routen gehören dem Prozess. Endet er, entfernt das System beides, es gibt also nichts aufzuräumen. Der Relay-Weg wird vor dem Adapter aufgebaut: Ohne Relay ändert sich nichts am Rechner. Bei einem Absturz bleibt das nur sicher, solange kein eigener Dienst den Adapter hält; für L2 muss er deshalb die Lease selbst überwachen.

**MTU 1264.** WireGuard braucht 32 Byte, das Relay 1 Byte für den Platz, zusammen 1297. QUIC-Pakete beginnen mit 1350 Byte Nutzlast, mit IPv6 und UDP also 1398 auf der Leitung. Passt das nicht, bricht die Verbindung mit einer klaren Meldung ab. Offen: Wege mit kleinerer MTU, etwa manche Mobilfunknetze.

**Paketfilter im Programm**, auf beiden Seiten, vor dem Adapter. Nur IPv4 ohne Optionen, TCP und UDP, freigegebene Ports des Gastgebers. Gäste beginnen, der Gastgeber antwortet nur. ICMP ist gesperrt, `ping` geht also nicht. Offen: Kommt ein Spiel ohne ICMP zurecht, wenn ein Paket zu groß ist?

**Schlüsseltausch zum Relay** nur mit X25519MLKEM768, ohne Rückfall. Der WireGuard-Teil darin ist nicht gegen Quantenrechner geschützt.

**Berechtigungen** für das Relay vergibt der Server je Platz neu und zieht sie beim Entfernen sofort zurück. Das einzelne Programm `wyrmlink-relay` mit festen Testwerten dient nur noch `tests/netz.sh`.

**Abweichungen von der Architektur in L2.** Keine Konten und keine Datenbank: Gastgeber weisen sich mit einem Kennwort des Servers aus, Runden liegen nur im Arbeitsspeicher und enden mit ihm. Das spart gespeicherte Daten und passt zu einem Server für Freunde. Links gelten eine Stunde statt zehn Minuten, weil Freunde nicht sofort lesen; dafür bestätigt der Gastgeber jeden Gast. Statt Fingerabdrücke zu vergleichen, steckt ein gemeinsamer WireGuard-Schlüssel im Link. Der Server erhält davon nur einen abgeleiteten Wert (HMAC-SHA256).

**Bekannte Grenze.** Wer den Link abfängt, bevor der Freund ihn benutzt, kann sich unter fremdem Namen melden. Der Gastgeber sieht dann eine Anfrage, und der Freund kommt mit demselben Link nicht mehr hinein.

**Kennwort des Servers** liegt in den Einstellungen der App im Klartext, unter Linux und macOS nur für den eigenen Benutzer lesbar.

## Offene Plattformfragen

- Windows: `wintun.dll` ist von WireGuard signiert und muss mitgeliefert werden. Die Lizenz der fertigen DLL ist gegen GPL-3.0 zu prüfen. Welche Windows-Firewall-Abfrage kommt beim Gastgeber?
- Windows und macOS: signierte Pakete brauchen ein Zertifikat beziehungsweise ein Apple-Entwicklerkonto.
- macOS: Der jetzige Weg (utun) braucht Root. Eine Network Extension braucht zusätzlich eine Berechtigung von Apple.
- Linux: Liegt das Hilfsprogramm in einem Ordner, den der Benutzer selbst ändern kann, könnte ein anderes Programm es austauschen. Pakete müssen es deshalb als root nach `/usr` legen.
- Zwei echte Rechner sind noch nicht getestet, ebenso kein echtes Spiel.

### Prüfung auf GitHub, Lauf 52371266923

- Linux samt Compose bestanden.
- Windows: Build bestanden, drei der sieben Runden-Tests nicht. Der Server legte gleich nach der letzten Nachricht auf, Windows verwarf sie dann. Der Server wartet jetzt bis zu zwei Sekunden, bis die Gegenseite auflegt, und gibt den Platz schon vorher frei. Lokal dreimal bestanden, danach auch unter Windows samt Test des Helfers (Lauf 52374431566).
- macOS lief nicht, GitHub hatte keinen freien Rechner.
