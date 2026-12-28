# WyrmLink · Ein privates Netz für den Spieleabend

> **In Arbeit, noch nicht benutzbar.** Es gibt noch keine App und keine Version zum Herunterladen, und die Sicherheit ist nicht unabhängig geprüft. Dieser Text beschreibt das Ziel, den wirklichen Stand zeigt [docs/STATUS.md](docs/STATUS.md).

**Planungsstand für Claude · kein ausführbares Produkt.** Ein Freund startet ein Spiel, die anderen folgen einem Link und kopieren die Spieladresse. Der Serverbetreiber stellt nur Vermittlung und bei Bedarf Weiterleitung bereit. Das Spiel läuft beim Gastgeber. Wyrmchime und Wyrmveil bleiben optional.

## Beispiel für die erste spielbare Version

**Gastgeber** klickt auf „Runde erstellen“, wählt „Minecraft Java · TCP 25565“ als anpassbares Beispiel, nennt die Runde Drachenhort und setzt das Ende auf 23 Uhr. Eine Prüfung zeigt, ob der Spielserver auf der virtuellen Adresse erreichbar ist. Er erzeugt je Freund einen eigenen Link. Auf dem Router zu Hause muss er nichts einstellen.

**Gast** öffnet den Link. Vor dem Beitritt sieht er Serverdomain, Gastgeber, Spiel, freigegebenen Port, Dauer und den Hinweis, dass eine Direktverbindung die öffentliche IP zeigen kann. „Beitreten“ sendet eine Anfrage. Nach Bestätigung durch den Gastgeber erscheint „Spieladresse kopieren“. Keine manuelle Schlüsselverwaltung. Ohne installierte App kann der Gast den Link nach Installation einfügen. Die Einrichtung des Netzwerkadapters kann einmalig Betriebssystemrechte erfordern.

**Im Spiel** zeigt die kompakte Ansicht Mitspieler, Direkt oder Relay, gemessene RTT, Paketverlust und Restzeit. Bei Problemen trennt „Verbindung prüfen“ die Fälle Tunnel offline, Spielserver nicht gestartet, falsche Bindung und Firewall soweit messbar. Unklare Ursachen klar als unbekannt kennzeichnen. „Entfernen“ beendet den Zugang eines Gasts. „Runde schließen“ beendet alle Verbindungen.

**Grenze des ersten Releases** sind Spiele mit direkter IPv4-Verbindung zum Host. Kein gemeinsames Heimnetz, kein Internet über Freunde, keine automatische LAN-Suche. Für Spiele mit zwingender Broadcast-Suche später nur gezielte, je Spiel geprüfte Erkennung anbieten. Spiele mit Anti-Cheat einzeln auf Kompatibilität testen. Keine Umgehung von Schutzfunktionen.

## Gestaltung und Bedienung

Native App für Windows, macOS und Linux mit denselben Grundelementen wie Wyrmchime. Eigene Bildmarke aus zwei ineinandergreifenden Drachenringen, Petrol und Mint auf Graphit. Im leeren Zustand genau zwei Hauptaktionen „Runde erstellen“ und „Einladung öffnen“. In der Runde steht die Spieladresse oben, daneben Kopieren. Darunter Spiel, Freigabe und Teilnehmer. Details wie MTU hinter „Diagnose“. Symbole und Text zusätzlich zur Farbe, heller Modus, Tastatursteuerung, deutsche und englische Texte, 200 % Skalierung. Beim Schließen klar zwischen „Im Hintergrund verbunden bleiben“ und „Trennen“ wählen lassen. Kein automatischer Beitritt beim Systemstart.

## Übergabe

[Implementierungsauftrag und Abnahme](CLAUDE.md) · [Technik und Sicherheitsgrenzen](ARCHITEKTUR.md)
