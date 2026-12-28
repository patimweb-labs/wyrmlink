# Arbeitsauftrag · WyrmLink

Lies docs/PLAN.md und ARCHITEKTUR.md. Arbeite nur in diesem Projekt. Beginne mit L0 und L1. Ziel des ersten Durchlaufs ist ein echter, isoliert getesteter Spielverkehr zwischen zwei Rechnern. Vor jedem nächsten Schritt Ergebnisse, reproduzierbare Befehle und offene Plattformfragen in docs/STATUS.md festhalten. Keine produktiven Routen auf dem Entwicklungsrechner ändern.

## Reihenfolge und Abnahme

- [ ] **L0 · Risiken zuerst.** Rust-Workspace, CI auf Windows, macOS und Linux. Adapter in isolierten VMs anlegen und entfernen. Lebenszyklus, Signierbedarf, MTU, WireGuard-Backend und Paketfilter dokumentieren. Unprivilegierter Server startet per Docker Compose. Abbruch nach halber Einrichtung hinterlässt keine Route.
- [ ] **L1 · Spielbarer Durchstich.** Zwei Clients, ein Relay, Testschlüssel, feste /32-Adressen nur in der Testumgebung. TCP-Echo und UDP-Testspiel durch den verschlüsselten Tunnel. Falsche Schlüssel und andere Ports abweisen. Mitschnitt am Relay mit synthetischen Testdaten prüfen. Nach Trennung sind ursprüngliche Routen und DNS identisch. Zielwert im kontrollierten LAN unter 5 ms zusätzlicher RTT im Median für direkten Verkehr später in L4, Relay separat messen.
- [ ] **L2 · Echte Einladung.** Anmeldung für Besitzer, Erstellen, Einlösen, Bestätigung und Widerruf in UI und API. Test mit zwei parallelen Einlösungen, abgelaufenem Link, Linkvorschau, gefälschtem Namen, Schlüsselwechsel und fehlendem Gastgeber. Ohne Bestätigung kein Verkehr. Rate-Limits, Kontingente und Löschung testen.
- [ ] **L3 · Isolation.** Dritten Rechner hinzufügen. Testdienst auf erlaubtem Port antwortet, zweiter Dienst bleibt unerreichbar. Gast zu Gast, Heimnetz, manipulierte Quelladresse und unerwartete Fragmente blockieren. Laufender UDP- und TCP-Verkehr endet beim Kick am Host binnen einer Sekunde. Nach Koordinatorausfall greift die 30-Sekunden-Grenze. Auch Neustart, Standby und abgestürzte GUI testen.
- [ ] **L4 · Direktverbindung.** ICE, Relay-Wechsel, Nur-Relay-Modus und Diagnose. Zwei echte Heimanschlüsse, Mobilfunk, doppeltes NAT, blockiertes UDP und WLAN-Wechsel erproben. Bei Wechsel zwischen erlaubten Pfaden bleiben Adressen gleich. Zielwert unter fünf Sekunden bis zum wiederhergestellten Testverkehr. Alle Isolationstests auf beiden Pfaden wiederholen.
- [ ] **L5 · Spieleabend.** Mindestens ein echtes TCP- und ein UDP-Spiel mit direkter IP testen. Versionen, Ports und Firewallbedarf dokumentieren. Alle neun Host/Gast-Kombinationen der drei Systeme prüfen. Zwei Stunden mit acht Geräten, RTT p50/p95, Jitter, Verlust, CPU und Relay-Traffic erfassen. Einladung bis kopierbarer Adresse nach Ersteinrichtung als Nutzertest in unter einer Minute anstreben.

Später optional Wyrmchime-Aktion „Spielrunde einladen“ mit separater Einladung pro Empfänger. Keine dauerhafte Netzwerkberechtigung durch einen Sprachkanal. Wyrmveil erhält keinerlei automatische Freigabe.

## Lieferumfang vor öffentlicher Freigabe

- [ ] Unit- und Integrationstests, Protokoll-Fuzztests, cargo fmt --check, cargo clippy mit Warnungen als Fehler, cargo test --workspace, Abhängigkeits- und Lizenzprüfung, versionierte Lockdatei.
- [ ] Dockerfile, compose.yaml, .env.example ohne Geheimnisse, dokumentierte Ports, Zertifikatserneuerung, Updates und Rollback auf frischer Maschine erproben. Keine automatische Veröffentlichung.
- [ ] Signierte Windows- und macOS-Pakete, macOS-Notarisierung, Linux-Paket mit prüfbarer Signatur. Deinstallation und Update von vorheriger Version testen. Keine Signaturschlüssel im Repository.
- [ ] Bedienungshilfe, Bedrohungsmodell, Datenschutz, SECURITY.md und unabhängige Sicherheitsprüfung vor öffentlicher Freigabe. Keine vertraulichen Inhalte in Diagnosen. Ungetestete Plattformen und verfehlte Zielwerte im Abnahmebericht ausweisen.
