# Stand

Stand 28.12.2026, Version 0.1.0. Es gibt kein Release, und nichts davon ist unabhängig geprüft.

## L0 · Risiken zuerst: auf Linux erledigt, Windows und macOS offen

| Punkt | Ergebnis |
| --- | --- |
| Rust-Workspace | `core`, `tunnel`, `platform`, `relay` und `node` (Testclient ohne Fenster). `desktop` und `coordinator` entstehen mit L2. |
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

## Befehle

```sh
cargo fmt --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
tests/netz.sh                      # Linux, ohne Root
podman build -t wyrmlink-relay:local .
```

`cargo test -p wyrmlink-platform -- --ignored` verändert das Netz wirklich und gehört nur in eine virtuelle Maschine.

## Entscheidungen

**WireGuard: BoringTun 0.7.1** (Cloudflare, BSD-3-Clause, Mai 2026). Läuft ohne Kernelmodul und gibt fertige Pakete heraus, die sich über jeden Weg schicken lassen. `defguard_boringtun` ist der aktivere Ableger und der Ausweichweg. Offen: Interoperabilität mit dem offiziellen WireGuard, `wg` ist hier nicht installiert.

**Lebenszyklus.** Adapter und Routen gehören dem Prozess. Endet er, entfernt das System beides, es gibt also nichts aufzuräumen. Der Relay-Weg wird vor dem Adapter aufgebaut: Ohne Relay ändert sich nichts am Rechner. Bei einem Absturz bleibt das nur sicher, solange kein eigener Dienst den Adapter hält; für L2 muss er deshalb die Lease selbst überwachen.

**MTU 1264.** WireGuard braucht 32 Byte, das Relay 1 Byte für den Platz, zusammen 1297. QUIC-Pakete beginnen mit 1350 Byte Nutzlast, mit IPv6 und UDP also 1398 auf der Leitung. Passt das nicht, bricht die Verbindung mit einer klaren Meldung ab. Offen: Wege mit kleinerer MTU, etwa manche Mobilfunknetze.

**Paketfilter im Programm**, auf beiden Seiten, vor dem Adapter. Nur IPv4 ohne Optionen, TCP und UDP, freigegebene Ports des Gastgebers. Gäste beginnen, der Gastgeber antwortet nur. ICMP ist gesperrt, `ping` geht also nicht. Offen: Kommt ein Spiel ohne ICMP zurecht, wenn ein Paket zu groß ist?

**Schlüsseltausch zum Relay** nur mit X25519MLKEM768, ohne Rückfall. Der WireGuard-Teil darin ist nicht gegen Quantenrechner geschützt.

**Berechtigungen** sind in L1 feste Testwerte in einer Datei ohne Ablauf. Kurzlebige kommen mit dem Koordinator in L2. Bis dahin gehört das Relay nicht ins Internet.

## Offene Plattformfragen

- Windows: `wintun.dll` ist von WireGuard signiert und muss mitgeliefert werden. Die Lizenz der fertigen DLL ist gegen GPL-3.0 zu prüfen. Welche Windows-Firewall-Abfrage kommt beim Gastgeber?
- Windows und macOS: signierte Pakete brauchen ein Zertifikat beziehungsweise ein Apple-Entwicklerkonto.
- macOS: Der jetzige Weg (utun) braucht Root. Eine Network Extension braucht zusätzlich eine Berechtigung von Apple.
- Linux: Der Client braucht `CAP_NET_ADMIN`. Der kleine Dienst mit geprüfter IPC aus der Architektur fehlt noch.
- Zwei echte Rechner sind noch nicht getestet, ebenso kein echtes Spiel.
- Healthcheck, TLS-Erneuerung und Datenbank fehlen, sie gehören zum Koordinator.
