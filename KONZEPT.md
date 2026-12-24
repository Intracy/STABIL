# STABIL: Live-Bildstabilisierung für IRL-Streams

Konzept, Stand 24.12.2026. Es gibt noch keinen Code. Zahlen mit „gemessen“ oder „simuliert“ stammen aus eigenen Vorversuchen (Abschnitt 9), Zahlen mit „Ziel“ oder „geschätzt“ sind noch nicht belegt.

## 1. Kurzfassung

STABIL sitzt auf dem Streaming-Server zwischen Empfang und Ausspielung. Es misst die Kamerabewegung aus dem Bild, berechnet eine ruhige virtuelle Kamerafahrt und verschiebt, dreht und skaliert jedes Bild passend. Der Beschnitt beträgt 10 bis 15 %.

| Entscheidung | Festlegung | Grund |
|---|---|---|
| Verfahren | Klassische Bildanalyse, kein neuronales Netz | Schnell, berechenbar, läuft ohne spezielle GPU |
| Vorausschau | 100 ms als Standard, einstellbar von 0 bis 200 ms | Größter Qualitätshebel, siehe Abschnitt 5 |
| Beschnitt | 12 % als Standard | Mehr brachte in der Simulation kaum etwas |
| Sprache | Rust | Rattle ist dafür ungeeignet, siehe Abschnitt 7 |
| RockSteady | Nicht übernehmbar | Geschlossene Technik von DJI, siehe Abschnitt 3 |
| Aufbau | Eigener Rechenkern, getrennt vom Videoprogramm | Derselbe Kern passt in OBS und in einen Server ohne Oberfläche |

## 2. Ziel und Grenzen

**Ziel:** ein für Zuschauer angenehmes, ruhiges Bild beim Stehen, Gehen und Schwenken mit einer kleinen Kamera auf einem Handstativ.

**Nicht Ziel:** Sport- und Rennsituationen, volle Drehungen der Kamera, ein immer waagerechter Horizont.

**Vorgaben**

- Eingang 1080p oder höher mit 30 oder 60 Bildern pro Sekunde
- Rechenzeit pro Bild höchstens 8 ms (Ziel). Bei 60 Bildern pro Sekunde stehen 16,7 ms zur Verfügung.
- Zusätzliche Verzögerung insgesamt höchstens 120 ms im Standardmodus (Ziel)
- Nie schwarze Ränder, nie ein Aussetzer: Im Zweifel geht das Bild unstabilisiert, aber im gleichen Ausschnitt weiter.

**Was 12 % Beschnitt bedeuten:** 88 % des Bildes bleiben, also 6 % Reserve pro Seite. Bei 1080p sind das 115 Pixel links und rechts sowie 65 Pixel oben und unten. Drehung kostet zusätzlich: 1° Verkippung braucht an den Bildecken rund 17 Pixel in der Höhe.

**Folge für die Aufnahme:** Die Kamera filmt weitwinkliger als gewünscht, also mit kürzerer Brennweite. Wird 1080p gesendet und beschnitten, muss leicht hochskaliert werden. Mit 1440p von der Kamera entfällt das, kostet aber Mobilfunk-Bitrate.

## 3. Was es schon gibt

| Lösung | Was sie kann | Für uns |
|---|---|---|
| **RockSteady** (DJI, nicht GoPro) und **HyperSmooth** (GoPro) | Stabilisierung direkt in der Kamera | Kein offener Code, Umbau nicht möglich. Dient als Vergleichsmaßstab. |
| **[Gyroflow](https://github.com/gyroflow/gyroflow)** | Sehr gute Stabilisierung aus Gyro-Daten, Kern in Rust, GPL-3.0 | [Live-Betrieb wird nicht unterstützt](https://docs.gyroflow.xyz/app/advanced-usage/live-feed-stabilization), weil es keinen Standard für die Übertragung von Gyro-Daten gibt |
| **[LiveVisionKit](https://github.com/Crowsinc/LiveVisionKit)** | OBS-Filter mit GPU-Stabilisierung in Echtzeit, GPL-3.0 | Am nächsten an unserem Ziel, aber seit April 2024 archiviert. Gute Referenz. |
| **[obs-stabilizer](https://github.com/azumag/obs-stabilizer)** | OBS-Filter mit OpenCV auf der CPU, GPL-2.0 | Laut Projekt 10 bis 16 ms pro Bild bei 1080p. Glättet mit gleitendem Mittel oder Kalman-Filter. Sofort als Vergleich nutzbar. |
| **[vid.stab](https://github.com/georgmartius/vid.stab)** und `deshake` in FFmpeg | Offline in zwei Durchgängen, `deshake` in einem | Zwei Durchgänge gehen live nicht, `deshake` liefert schlechtere Ergebnisse |
| **[MeshFlow](https://www.microsoft.com/en-us/research/?p=737428)** (2016) | Stabilisierung mit einem Bild Verzögerung über ein Bewegungsgitter | Vorlage für Ausbaustufe 2 |
| **[Minimum Latency Deep Online Stabilization](https://arxiv.org/abs/2212.02073)** (2022), **[LightStab](https://arxiv.org/abs/2602.23141)** (2026) | Neuronale Netze ohne Blick in die Zukunft | Erst prüfen, wenn das klassische Verfahren nicht reicht |

**Eigene Umsetzung statt Umbau:** Gyroflow löst ein anderes Problem, LiveVisionKit wird nicht mehr gepflegt. Wer deren Code übernimmt, übernimmt auch die GPL. Wir nutzen die veröffentlichten Ideen und schreiben den Kern neu.

### Zuerst testen: die Stabilisierung in der Kamera

Kamerainterne Stabilisierung hat zwei Vorteile, die ein Server nicht aufholen kann: Sie kennt die Gyro-Daten und arbeitet vor der Videokompression. Laut einer im [DJI-Forum](https://forum.dji.com/forum.php?mod=viewthread&tid=292612) zitierten Support-Antwort ist RockSteady bei der Osmo Action 3 im Livestream sogar immer aktiv. Ob das für die eigene Kamera gilt, muss ein Test zeigen.

Deshalb vergleicht Phase 0 drei Varianten: nur Kamera, nur Server, beides. Reicht die Kamera allein, wird STABIL kleiner oder überflüssig.

## 4. Der Algorithmus

```mermaid
flowchart LR
    A[Livebild] --> B[Kleines Graubild<br/>480 x 270]
    A --> P[Bildpuffer<br/>100 ms]
    B --> C[Bewegung messen]
    C --> D[Kamerabewegung<br/>herausrechnen]
    D --> E[Ruhige Fahrt<br/>berechnen]
    E --> F[Bild verschieben,<br/>drehen, skalieren]
    P --> F
    F --> G[Overlays, Encoder,<br/>Plattformen]
```

**Schritt 1: Bewegung messen.** Das Bild wird auf 480 × 270 verkleinert. Darin werden rund 200 markante Punkte ins nächste Bild verfolgt (Lucas-Kanade). Die Punkte werden gleichmäßig über ein Raster verteilt, damit nicht alle auf einer Person oder einem Schild landen.

**Schritt 2: Kamerabewegung herausrechnen.** Aus den Punktbewegungen wird per RANSAC eine gemeinsame Bewegung bestimmt: Verschiebung, Drehung, Zoom. Punkte auf Passanten oder Autos widersprechen der Mehrheit und fallen heraus. Der Anteil der passenden Punkte ist zugleich das Maß, wie sehr dem Ergebnis zu trauen ist.

**Schritt 3: Ruhige Fahrt berechnen.** Das ist der Kern. Für jedes Bild wird eine kleine Optimierungsaufgabe über etwa 1,5 Sekunden gelöst:

- Die virtuelle Kamera soll möglichst wenig beschleunigen und ruckeln.
- Sie soll der echten Kamera langfristig folgen, damit Schwenks erhalten bleiben.
- Sie darf die Beschnittreserve nie überschreiten. Das ist eine feste Grenze und keine Empfehlung, deshalb kann es keine schwarzen Ränder geben.
- Bereits gesendete Bilder stehen fest. Die Bilder im Puffer sind bekannt, alles danach wird als „Kamera bleibt stehen“ angenommen.

Ein einfacher Tiefpass kennt weder die Grenze noch die Zukunft und stößt deshalb bei Schwenks hart an den Rand. Die Vorausschau ist hier nur ein Parameter. Derselbe Code läuft mit 0, 100 oder 200 ms.

**Schritt 4: Bild ausgeben.** Verschieben, Drehen und Skalieren passieren in einem einzigen GPU-Schritt mit hochwertiger Skalierung. So wird das Bild nur einmal neu abgetastet und bleibt scharf.

### Störfälle

| Situation | Verhalten |
|---|---|
| Zu wenig Struktur (Nacht, Himmel, weiße Wand) | Stärke sanft zurücknehmen, Ausschnitt gleitet zur Mitte |
| Verbindung hakt, Bilder fehlen oder doppeln sich | Über Zeitstempel und Bildvergleich erkennen, nicht als Stillstand der Kamera werten |
| Harter Schnitt oder Neuverbindung | Verlauf zurücksetzen, neu beginnen |
| Eingeblendete Kamera-Anzeigen oder Logos | Bereich per Maske von der Messung ausschließen |
| Rechenzeit überschritten | Letzte Korrektur weiterführen, Bild pünktlich ausgeben |

### Selfie-Ansicht

Hält man das Handstativ und filmt sich selbst, bewegt sich die Person kaum im Bild, der Hintergrund aber stark. Wird der Hintergrund ruhiggestellt, wackelt die Person. Dafür gibt es zwei Betriebsarten: **Umgebung** (Standard) und **Person** (Messung im Gesichts- und Oberkörperbereich). Einen ähnlichen Weg geht [Steadiface](https://arxiv.org/abs/1905.01382). Eine automatische Umschaltung kommt erst später.

## 5. Warum 100 ms Vorausschau

Simuliert wurden Stehen, Gehen und sechs Schwenks bei 12 % Beschnitt. Die Tabelle zeigt, wie viel der störenden Beschleunigung übrig bleibt. Weniger ist besser.

| Verfahren | Gehen, 30 fps | Schwenk, 30 fps | Schwenk, 60 fps |
|---|---|---|---|
| Einfacher Tiefpass (0,5 Hz) | 9 % | 45 % | 57 % |
| STABIL, 0 ms | 2 % | 49 % | 80 % |
| STABIL, 33 ms | 1 % | 26 % | 37 % |
| STABIL, 67 ms | 1 % | 17 % | 22 % |
| **STABIL, 100 ms** | **1 %** | **13 %** | **15 %** |
| STABIL, 200 ms | 1 % | 8 % | 10 % |
| STABIL, 500 ms | 1 % | 9 % | 7 % |

„Gehen“ meint hier die waagerechte Bewegung außerhalb der Schwenks.

- **Ohne Schwenk** reicht 0 ms fast aus.
- **Beim Schwenken** entscheidet die Vorausschau. Ohne sie ist STABIL nicht besser als ein einfacher Filter.
- **Ab 200 ms** wird der Gewinn klein.
- **Mehr Beschnitt ersetzt keine Vorausschau:** 10, 12 und 15 % lagen bei 100 ms fast gleichauf (12 bis 14 % im Schwenk). Erst bei doppelt so starkem Wackeln hilft mehr Reserve etwas.

Weil IRL-Streams über Mobilfunk ohnehin gepuffert werden, fallen 100 ms für Zuschauer nicht ins Gewicht. Der Ton muss um denselben Wert verzögert werden.

## 6. Zeitbudget pro Bild

| Schritt | Zeit | Stand |
|---|---|---|
| Verkleinern und Graubild | 1,4 ms | gemessen, entfällt teilweise, weil Decoder das Helligkeitsbild direkt liefern |
| Punkte finden | 1,1 ms | gemessen |
| Punkte verfolgen | 1,5 ms | gemessen |
| Gemeinsame Bewegung | 0,1 ms | gemessen |
| Ruhige Fahrt | unter 0,5 ms | geschätzt |
| Bild ausgeben (GPU) | unter 1 ms | geschätzt |
| **Summe** | **rund 5,5 ms** | Ziel: höchstens 8 ms |

Gemessen wurde mit OpenCV auf einem einzigen Kern eines Serverprozessors mit 2,3 GHz. Die CPU reicht also für die Messung aus. NVIDIAs Hardware-Einheit für optischen Fluss ist deshalb nicht eingeplant. Sie wäre zudem an einen Hersteller gebunden.

## 7. Technik

### Sprache: Rust

[Rattle](https://github.com/anthropics/rattle), die neue Sprache von Anthropic (veröffentlicht am 17.12.2026), ist Rust ähnlich und beweist mathematisch, dass Code korrekt ist. Für STABIL passt sie derzeit nicht:

- Sie läuft nur auf Linux mit x86-64, also weder auf Windows noch auf dem Mac.
- Sie ist eine Forschungsvorschau, wird nicht gepflegt und ist nicht für den Produktivbetrieb gedacht.
- Die Standardbibliothek ist unvollständig, ein Paketmanager fehlt. Fertige Anbindungen an Video und GPU gibt es damit nicht.

Rust liefert die nötige Geschwindigkeit ohne Speicherbereinigung, die Pausen verursachen könnte, und läuft auf allen drei Systemen. Die wichtigste Zusage („nie schwarze Ränder“) sichern wir mit automatischen Tests über zufällige Kamerabewegungen ab.

### Aufbau

| Baustein | Aufgabe |
|---|---|
| `stabil-core` | Der Algorithmus. Bekommt kleine Graubilder mit Zeitstempel und liefert pro Bild eine Korrekturmatrix. Kennt weder Dateien noch Netzwerk noch GPU. |
| `stabil-cli` | Testprogramm: Videodatei hinein, stabilisierte Datei und Messwerte heraus |
| `stabil-obs` | Filter für OBS. Nutzt die Grafikschicht von OBS, das Bild bleibt auf der GPU. |
| `stabil-gst` | Alternative für einen Server ohne Oberfläche, als GStreamer-Element |

Weil der Kern nur eine Matrix liefert, wird das große Bild nie zwischen GPU und Arbeitsspeicher kopiert.

**Empfehlung:** Läuft auf dem Server OBS, kommt zuerst `stabil-obs`. Dort wird ohnehin dekodiert und neu kodiert, es entsteht also kein zusätzlicher Qualitätsverlust. Läuft dort kein OBS, kommt zuerst `stabil-gst`. Der Filter liegt immer vor den Overlays, sonst wackeln diese mit.

**Einstellungen im Betrieb:** Stärke, Beschnitt, Vorausschau, Betriebsart (Umgebung oder Person), An/Aus ohne Bildsprung. Dazu eine Diagnoseansicht mit Punkten, Beschnittreserve und Rechenzeit.

## 8. Was Software nicht retten kann

- **Bewegungsunschärfe:** Bei wenig Licht belichtet die Kamera länger, Schritte verwischen das Bild. Danach steht es ruhig, pulsiert aber unscharf. Abhilfe ist eine kurze Belichtungszeit, als Startwert 1/120 s oder kürzer.
- **Rolling Shutter:** Der Sensor liest zeilenweise aus, schnelle Stöße verbiegen das Bild. Ausbaustufe 2 korrigiert das zeilenweise.
- **Nähe und Tiefe:** Beim Gehen verschieben sich nahe und ferne Dinge unterschiedlich. Eine gemeinsame Korrektur kann nur eine Ebene ruhigstellen.
- **Niedrige Bitrate:** Blockartefakte stören die Messung und werden durch das Hochskalieren sichtbarer.

## 9. Vorversuche und ihre Aussagekraft

**Bewegungsmessung:** 240 künstliche Bilder in 1080p mit 30 fps, H.264 mit 6 Mbit/s, dazu ein eigenständig bewegtes Objekt auf rund einem Drittel der Fläche. Der mittlere Fehler lag bei 0,08 Pixeln, 95 % der Bilder lagen unter 0,20 Pixeln.

**Glättung:** Sechs Läufe zu je 60 Sekunden mit Gehrhythmus um 1,9 Hz, Handzittern von 3 bis 9 Hz und Schwenks bis 90 % der Bildbreite pro Sekunde.

Beides ist künstliches Material ohne Unschärfe, Rolling Shutter, Tiefe oder Verbindungsabbrüche. Die Versuche zeigen, welche Richtung stimmt. Echte Aufnahmen werden schlechter abschneiden.

## 10. Vorgehen

| Phase | Ergebnis | Fertig, wenn |
|---|---|---|
| **0. Testmaterial** | Kurze Clips der echten Kamera: Stehen, Gehen, Treppe, Schwenk, Nacht, Selfie. Je einmal mit und ohne Kamera-Stabilisierung, über die echte Funkstrecke. | Klar ist, was die Kamera allein leistet |
| **1. Kern und Testprogramm** | `stabil-core` und `stabil-cli` | Auf allen Clips keine schwarzen Ränder, höchstens 8 ms pro Bild, sichtbar ruhiger als obs-stabilizer |
| **2. Livebetrieb** | `stabil-obs` oder `stabil-gst` | Vier Stunden Dauerlauf ohne Aussetzer, Ton synchron, Funkabbrüche überstanden |
| **3. Ausbau nach Bedarf** | Rolling-Shutter-Korrektur, Bewegungsgitter, automatische Personen-Erkennung | Nur bauen, was in den Clips wirklich stört |

Bewertet wird mit Messwerten (Restbeschleunigung, Anteil am Beschnittanschlag, Rechenzeit) und mit einem Blindvergleich nebeneinander, denn entscheidend ist der Eindruck der Zuschauer.

## 11. Offene Fragen

1. Welche Kamera ist es, und lässt sich ihre Stabilisierung im Livestream abschalten?
2. Was läuft auf dem Streaming-Server: OBS oder etwas anderes, welches Betriebssystem, welche GPU?
3. Mit welcher Auflösung, Bildrate und Bitrate kommt das Signal an?
4. Wird überwiegend die Umgebung oder die eigene Person gefilmt?
5. Soll das Projekt offen lizenziert werden? Ein OBS-Plugin wird üblicherweise unter GPL veröffentlicht, der Kern kann getrennt lizenziert werden.
