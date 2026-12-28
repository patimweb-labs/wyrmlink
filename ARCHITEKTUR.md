# Architekturentscheidungen

## Wer wem vertraut

Der Betreiber verwaltet Konten, Mitgliedschaften, öffentliche Schlüssel und Adressvergabe. Er sieht Zeiten, IP-Adressen und Verkehrsvolumen. Ein kompromittierter Betreiber könnte Schlüssel bei der ersten Begegnung austauschen. Daher Gerätefingerprints über einen unabhängigen Kanal prüfen und lokal binden. Bei Schlüsselwechsel Zugang sperren und erneut bestätigen. Die Einladung allein erteilt keine Netzwerkrechte. Von einem bösartigen Gast und manipulierten Spielpaketen ausgehen. Auch ein freigegebener Spielserver braucht Updates und eigene Anmeldung.

## Komponenten

- Rust-Workspace mit desktop (eframe), core (Räume, Rollen, Protokoll), tunnel (WireGuard, Paketfilter, Transport), platform (Netzwerkadapter), coordinator und relay. Für den Pilotbetrieb ein Serverprozess mit getrennten Modulen, SQLite und Migrationen. Ohne GUI und ohne Zugriff auf Host-Netzwerkadapter im Container betreiben. Compose mit persistenter Datenbank, TLS, Healthcheck, beschränkten Ressourcen und dokumentiertem Restore. Öffentlich TCP 443 für API und Ereignisse, UDP 443 für QUIC-Relay. Für spätere STUN-Ermittlung separaten UDP-Endpunkt einplanen, z. B. 3478. Keine Inbound-Regel am Heimrouter voraussetzen.
- Bestehende WireGuard-Implementierung verwenden. Als ersten Kandidaten BoringTun im Userspace prüfen, damit dieselben verschlüsselten Pakete direkt oder über Relay laufen können. Wartungsstand, Plattformunterstützung, Lizenz und Sicherheitsupdates sind Entscheidungskriterien. Gegen offizielle WireGuard-Implementierung auf Interoperabilität testen. Bei ungeeignetem Backend Architekturentscheidung vor Entwicklung der UI neu treffen. Keine selbst entworfene Kryptografie.
- Kleiner lokaler Dienst nur für Adapter, eindeutig begrenzte Routen und Firewallregeln. Windows signierter Wintun-Adapter, Linux TUN, macOS Network Extension mit erforderlichen Berechtigungen als frühe Machbarkeitstests. Privilegierte Operationen über lokal authentifizierte, typisierte IPC mit Prüfung des aufrufenden Benutzers. Keine Shell-Befehle aus UI oder Netzwerk übernehmen. Dienst entfernt eigene Regeln bei Lease-Ablauf oder Absturz des Clients. Im Normalbetrieb läuft die Oberfläche ohne erhöhte Rechte.
- Für den ersten Test funktionieren zwei Geräte über das Relay. Pro Richtung verschlüsselte WireGuard-Pakete in QUIC DATAGRAM mit kurzlebiger, an Raum und Gegenstelle gebundener Relay-Berechtigung. Relay entschlüsselt nur die äußere Transportschicht. Kein offener Weiterleitungsdienst, keine frei wählbaren IP-Ziele. Paketgrößen und Rate begrenzen. Maximale Datagrammgröße messen und Tunnel-MTU abzüglich sämtlicher Header festlegen. Zu große Pakete kontrolliert behandeln, keine stillen Hänger. Wenn UDP gesperrt ist, Fehler konkret anzeigen. TCP-Transport erst nach separatem Latenztest.
- Vor öffentlicher Beta direkte UDP-Wege über etablierte ICE/STUN-Bibliothek ergänzen. Nur autorisierte Peers testen. Pfad erst nach bestätigtem WireGuard-Handshake nutzen. Bei Verlust zum Relay wechseln, virtuelle Adressen stabil halten. Modus „Nur Relay“ unterdrückt Austausch direkter Kandidaten. TLS 1.3 für API und QUIC, hybride Gruppe X25519MLKEM768 mit rustls auf Kompatibilität testen. WireGuard selbst verwendet sein eigenes Protokoll. Kein Versprechen vollständiger Post-Quanten-Sicherheit.

## Einladungen und Lebenszyklus

1. Betreiber richtet einen Besitzer über lokalen Bootstrap ein. Zum Erstellen von Räumen ist ein authentifiziertes Konto nötig, vorzugsweise OIDC mit PKCE über Systembrowser. Gäste brauchen kein Konto. Host kann Räume schließen und Geräte entfernen. Gäste dürfen nur sich selbst abmelden.
2. POST /v1/rooms mit erlaubtem Spielprofil, Laufzeit und Platzlimit. Pilotgrenze acht Geräte einschließlich Host, ein aktiver Raum pro Gerät, Standard vier und maximal zwölf Stunden. Raum erhält eine konfliktfreie private IPv4-Auswahl. Vor Installation bei jedem Teilnehmer vorhandene Routen einschließlich anderer VPNs prüfen, bei Konflikt neu zuweisen oder verständlich abbrechen.
3. POST /v1/rooms/{id}/invites erzeugt 32 zufällige Bytes pro Gast. HTTPS-Link mit Geheimnis im Fragment, nur Digest und Ablaufzeit serverseitig speichern. Keine Drittinhalte, Referrer, Analytics oder automatische Einlösung auf GET. Betriebssystem-Linkzuordnung verifizieren, alternativ Link in App einfügen. Unbekannte Serverdomain explizit bestätigen. Nie Einladungen in Prozessargumenten, Diagnose oder Logs speichern.
4. App erzeugt frisches WireGuard-Schlüsselpaar pro Runde lokal. POST /v1/claims über TLS mit Geheimnis und öffentlichem Schlüssel nach bewusstem Klick. Innerhalb von zehn Minuten atomar einmal einlösbar. Parallele Einlösung exakt einmal erfolgreich. Anfrage nach 90 Sekunden verwerfen. Ein abgelehnter Gast braucht einen neuen Link.
5. Host und Gast prüfen Gerätefingerprints unabhängig, etwa über einen bestehenden vertrauenswürdigen Chat. Host genehmigt einen konkreten Schlüssel und das angezeigte Portprofil. Freigabe vor Ort speichern. Kurzlebige Sitzungstokens getrennt vom WireGuard-Schlüssel behandeln. Private Schlüssel nur lokal im Arbeitsspeicher, langfristige Kontotokens in der Systemschlüsselablage. WSS /v1/events liefert versionierte Änderungen mit steigender Revision. Bei Lücken neu synchronisieren, bis dahin blockieren.
6. Host entfernt bei Kick zuerst lokal den Peer, seine Regeln, bestehende Flüsse und Relay-Zuordnung. Dann DELETE /v1/rooms/{id}/members/{member} bestätigen lassen. Keine Wiederzulassung über alte Tokens. Bei Ausfall der Steuerverbindung spätestens nach 30 Sekunden ohne erneuerte Berechtigung lokal sperren, auch auf Direktpfaden. Raumende und Verlassen entfernen zusätzlich Schlüssel, Adapter und eigene Routen. Ablauf lokal mit monotoner Uhr überwachen. Nach Standby erst erneut prüfen.

## Netzgrenzen als verbindliche Tests

| Quelle | Ziel | Entscheidung |
|---|---|---|
| Gast | virtuelle Host-IP und freigegebene TCP/UDP-Ports | Erlauben |
| Host | Gast | Nur Antworten auf zulässige Flüsse, UDP mit kurzer Zuordnung |
| Gast A | Gast B | Sperren, keine Peerkonfiguration |
| Jeder Peer | Heimnetz, Internetgateway, andere lokale Dienste | Sperren |
| Unbekannter Schlüssel oder falsche innere Quell-IP | alle | Verwerfen |

Nur einzelne /32-Routen. Kein Standardgateway, DNS-Wechsel, NAT, Bridging oder IP-Forwarding. Host prüft vor Übergabe an den Netzwerkadapter Quellbindung, Ziel, Protokoll, Port und Zustand selbst. Auch am Gast eingehend filtern. Für V1 nicht unterstützte Protokolle, Fragmente und IPv6 im Tunnel verwerfen. Normales IPv6 des Rechners unverändert lassen. Paketfilter mit etablierter Bibliothek umsetzen und fehlerhafte Pakete testen. Eine Portfreigabe identifiziert keinen Prozess. Nutzer darauf hinweisen und niemals die allgemeine Systemfirewall abschalten.

Technische Referenzen sind [WireGuard-Protokoll](https://www.wireguard.com/protocol/), [Plattformintegration](https://www.wireguard.com/embedding/), [BoringTun](https://github.com/cloudflare/boringtun) und [QUIC DATAGRAM](https://www.rfc-editor.org/rfc/rfc9221.html).
