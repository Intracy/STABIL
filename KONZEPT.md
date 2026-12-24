# STABIL: Live-Bildstabilisierung für IRL-Streams

Stand 24.12.2026. Version 0.1 ist gebaut, Bedienung siehe [README](README.md). Alle Messwerte stammen von künstlichem Testmaterial (Abschnitt 9). Der Test mit echten IRL-Aufnahmen steht noch aus.

## 1. Kurzfassung

STABIL sitzt auf dem Streaming-Server zwischen Empfang und Ausspielung. Es misst die Kamerabewegung aus dem Bild, berechnet eine ruhige virtuelle Kamerafahrt und verschiebt, dreht und skaliert jedes Bild passend. Der Beschnitt beträgt 10 bis 15 %.

| Entscheidung | Festlegung | Grund |
|---|---|---|
| Verfahren | Klassische Bildanalyse, kein neuronales Netz | Schnell, berechenbar, läuft ohne spezielle GPU |
| Vorausschau | 100 ms als Standard, einstellbar von 0 bis 200 ms | Größter Qualitätshebel, siehe Abschnitt 5 |
| Beschnitt | 12 % als Standard | Mehr brachte in der Simulation kaum etwas |
| Sprache | Rust | Rattle ist dafür ungeeignet, siehe Abschnitt 7 |
| RockSteady | Nicht übernehmbar | Geschlossene Technik von DJI, siehe Abschnitt 3 |
| Aufbau | Ein Rechenkern, zwei Varianten: OBS-Plugin und eigenständiges Programm | Gleiches Verhalten in OBS und auf dem Server |
| Selfies | Gesicht und Oberkörper haben Vorrang vor dem Hintergrund | Sonst wackelt die Person stärker als im Original, siehe Abschnitt 9 |

## 2. Ziel und Grenzen

**Ausgangslage:** Die Kamera hat keine eigene Live-Stabilisierung und liefert keine Gyro-Daten. Gefilmt werden die Umgebung und die eigene Person.

**Ziel:** ein für Zuschauer angenehmes, ruhiges Bild beim Stehen, Gehen und Schwenken mit einer kleinen Kamera auf einem Handstativ.

**Nicht Ziel:** Sport- und Rennsituationen, volle Drehungen der Kamera, ein immer waagerechter Horizont.

**Vorgaben**

- Eingang 1080p oder höher mit 30 oder 60 Bildern pro Sekunde
- Rechenzeit pro Bild höchstens 8 ms (Ziel). Bei 60 Bildern pro Sekunde stehen 16,7 ms zur Verfügung.
- Verzögerung im Standardmodus: 100 ms Vorausschau. In OBS kommen zwei Bilder für Auslesen und Messung dazu, zusammen 133 ms bei 60 fps und 167 ms bei 30 fps.
- Nie schwarze Ränder, nie ein Aussetzer: Im Zweifel geht das Bild unstabilisiert, aber im gleichen Ausschnitt weiter.

**Was 12 % Beschnitt bedeuten:** 88 % des Bildes bleiben, also 6 % Reserve pro Seite. Bei 1080p sind das 115 Pixel links und rechts sowie 65 Pixel oben und unten. Drehung kostet zusätzlich: 1° Verkippung braucht an den Bildecken rund 17 Pixel in der Höhe.

**Folge für die Aufnahme:** Die Kamera filmt weitwinkliger als gewünscht, also mit kürzerer Brennweite. Wird 1080p gesendet und beschnitten, muss leicht hochskaliert werden. Mit 1440p von der Kamera entfällt das, kostet aber Mobilfunk-Bitrate.

## 3. Was es schon gibt

| Lösung | Was sie kann | Für uns |
|---|---|---|
| **RockSteady** (DJI, nicht GoPro) und **HyperSmooth** (GoPro) | Stabilisierung direkt in der Kamera | Kein offener Code, Umbau nicht möglich. Braucht außerdem die Gyro-Daten der Kamera. |
| **[Gyroflow](https://github.com/gyroflow/gyroflow)** | Sehr gute Stabilisierung aus Gyro-Daten, Kern in Rust, GPL-3.0 | [Live-Betrieb wird nicht unterstützt](https://docs.gyroflow.xyz/app/advanced-usage/live-feed-stabilization), weil es keinen Standard für die Übertragung von Gyro-Daten gibt |
| **[LiveVisionKit](https://github.com/Crowsinc/LiveVisionKit)** | OBS-Filter mit GPU-Stabilisierung in Echtzeit, GPL-3.0 | Am nächsten an unserem Ziel, aber seit April 2024 archiviert. Gute Referenz. |
| **[obs-stabilizer](https://github.com/azumag/obs-stabilizer)** | OBS-Filter mit OpenCV auf der CPU, GPL-2.0 | Laut Projekt 10 bis 16 ms pro Bild bei 1080p. Glättet mit gleitendem Mittel oder Kalman-Filter. Sofort als Vergleich nutzbar. |
| **[vid.stab](https://github.com/georgmartius/vid.stab)** und `deshake` in FFmpeg | Offline in zwei Durchgängen, `deshake` in einem | Zwei Durchgänge gehen live nicht, `deshake` liefert schlechtere Ergebnisse |
| **[MeshFlow](https://www.microsoft.com/en-us/research/?p=737428)** (2016) | Stabilisierung mit einem Bild Verzögerung über ein Bewegungsgitter | Vorlage für Ausbaustufe 2 |
| **[Minimum Latency Deep Online Stabilization](https://arxiv.org/abs/2212.02073)** (2022), **[LightStab](https://arxiv.org/abs/2602.23141)** (2026) | Neuronale Netze ohne Blick in die Zukunft | Erst prüfen, wenn das klassische Verfahren nicht reicht |

**Eigene Umsetzung statt Umbau:** Gyroflow löst ein anderes Problem, LiveVisionKit wird nicht mehr gepflegt. Wer deren Code übernimmt, übernimmt auch die GPL. Wir nutzen die veröffentlichten Ideen und schreiben den Kern neu.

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

Hält man das Handstativ und filmt sich selbst, bewegt sich die Person kaum im Bild, der Hintergrund aber stark. Wird der Hintergrund ruhiggestellt, wackelt die Person. Deshalb wechselt bei Selfies der Bezug:

1. **Gesicht finden:** Das kleine Erkennungsnetz YuNet sucht fünfmal pro Sekunde nach Gesichtern, in einem eigenen Thread. Dazwischen wird der Bereich mitverfolgt.
2. **Selfie erkennen:** Ist ein Gesicht höher als 13 % des Bildes, gilt die Aufnahme als Selfie. Passanten liegen meist darunter.
3. **Person ruhig halten:** Die Verschiebung kommt aus Punkten auf Augen- und Stirnpartie (doppelt gewichtet) und Oberkörper. Der Mund zählt nicht mit, damit Sprechen nicht stört. Die Drehung kommt weiter aus der Umgebung, sonst würde ein Nicken das Bild kippen.
4. **Weich wechseln:** Der Übergang dauert eine halbe Sekunde. Dreht sich der Kopf kurz weg, bleibt die Person noch 1,5 Sekunden der Bezug.

Einen ähnlichen Weg geht [Steadiface](https://arxiv.org/abs/1905.01382). Bei Bedarf lässt sich Umgebung oder Person fest einstellen.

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

## 6. Rechenzeit pro Bild

Gemessen auf einem Serverprozessor mit 2,3 GHz und zwei Kernen, ohne Grafikkarte.

| Schritt | Zeit |
|---|---|
| Messung (Punkte finden, verfolgen, gemeinsame Bewegung) | 2,2 ms |
| Gesichtserkennung, fünfmal pro Sekunde im eigenen Thread | 4 bis 5 ms je Durchgang |
| Messung und Planung zusammen, im laufenden OBS | rund 4 ms |
| Bildausgabe 1080p auf der CPU, zwei Threads (nur ohne OBS) | 6 ms |

Das eigenständige Programm schaffte damit gut 80 Bilder pro Sekunde in 1080p, ohne Empfang und Encoder. In OBS macht die Grafikkarte die Bildausgabe. Deren Zeit ist auf echter Hardware noch nicht gemessen.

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
| `stabil-core` | Der Algorithmus. Bekommt kleine Graubilder und liefert pro Bild eine Korrektur. Kennt weder Dateien noch Netzwerk noch GPU. |
| `stabil-obs` | Filter für OBS ab Version 28. Das große Bild bleibt auf der GPU, die Messung läuft im eigenen Thread. |
| `stabil` | Eigenständiges Programm für den Server: `live` (SRT, RTMP und alles andere, was FFmpeg kann), `pipe` für eigene Ketten, `file` zum Testen. |

Das eigenständige Programm nutzt FFmpeg für Empfang und Ausgabe. Bild und Ton werden dabei lückenlos ab null gezählt, dadurch bleiben sie ohne Zeitstempel-Abgleich synchron. Der Preis ist eine zusätzliche Dekodierung und Kodierung. Wer ohnehin OBS auf dem Server nutzt, nimmt deshalb besser das Plugin.

Der Filter liegt immer vor den Overlays, sonst wackeln diese mit.

## 8. Was Software nicht retten kann

- **Bewegungsunschärfe:** Bei wenig Licht belichtet die Kamera länger, Schritte verwischen das Bild. Danach steht es ruhig, pulsiert aber unscharf. Abhilfe ist eine kurze Belichtungszeit, als Startwert 1/120 s oder kürzer.
- **Rolling Shutter:** Der Sensor liest zeilenweise aus, schnelle Stöße verbiegen das Bild. Ausbaustufe 2 korrigiert das zeilenweise.
- **Nähe und Tiefe:** Beim Gehen verschieben sich nahe und ferne Dinge unterschiedlich. Eine gemeinsame Korrektur kann nur eine Ebene ruhigstellen.
- **Niedrige Bitrate:** Blockartefakte stören die Messung und werden durch das Hochskalieren sichtbarer.

## 9. Messergebnisse

Testclips in 1080p mit 30 fps und 6 Mbit/s, mit Gehrhythmus, Handzittern, Verkippung, Unschärfe, Rauschen und einem Passanten. Angegeben ist, wie viel der störenden Beschleunigung übrig bleibt, gegen die bekannte wahre Bewegung gerechnet.

| Szene | Was ruhig sein soll | Rest |
|---|---|---|
| Stehen und Gehen | Umgebung | 1 % |
| Schwenk | Umgebung | 11 % |
| Schneller Schwenk | Umgebung | 22 % |
| Selfie im Gehen | Person | 4 % |
| Selfie im Gehen, **ohne** Personen-Bezug | Person | 249 % |

Die letzte Zeile zeigt, warum der Personen-Bezug nötig ist: Eine reine Umgebungs-Stabilisierung macht Selfies schlechter.

**In OBS** (Engine 30.0.2, Linux): Im selben Selfie-Clip sank die Beschleunigung des Gesichts von 5,6 auf 0,2 Pixel je Bild². Einstellungen ändern und Filter umschalten im Betrieb ergab kein schwarzes Bild.

**Auf dem Server:** SRT hinein, SRT hinaus, mit einem Verbindungsabbruch dazwischen. Der Ausgang lief durch, nach dem Abbruch ging es mit der Kamera weiter.

**Einschränkung:** Das Material ist künstlich. Es fehlen räumliche Tiefe, Rolling Shutter, Nacht und Kopfdrehungen. Echte Aufnahmen werden schlechter abschneiden.

## 10. Wie es weitergeht

1. **Echte Clips testen** (`stabil file … --compare`): Gehen, Treppe, Schwenk, Nacht, Selfie. Danach Stärke und Selfie-Schwelle nachstellen.
2. **Dauerlauf** über mehrere Stunden auf dem echten Setup, mit Blick auf Ton und Rechenzeit.
3. **Ausbau nur nach Bedarf:** Rolling-Shutter-Korrektur, Bewegungsgitter gegen Tiefeneffekte.

Offen ist, unter welcher Lizenz das Projekt stehen soll. OBS-Plugins werden üblicherweise unter GPL veröffentlicht.
