# STABIL

**Ruhiges Bild für IRL-Streams, live und ohne Gimbal.**

STABIL gleicht das Wackeln einer Handkamera aus, während du streamst. Beim Gehen bleibt die Umgebung ruhig, bei Selfies Gesicht und Oberkörper. Die Kamera braucht dafür weder eine eigene Stabilisierung noch Gyro-Daten. Du nutzt es als Filter in OBS oder als eigenständiges Programm auf dem Streaming-Server.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/vergleich-dark.svg">
  <img alt="Senkrechte Bildbewegung beim Gehen: ohne STABIL schwankt das Bild um 99 Pixel, mit STABIL um 4 Pixel" src="docs/vergleich-light.svg" width="880">
</picture>

<sub>Senkrechte Bewegung des Bildes beim Gehen, in Pixeln bei 1080p. Gemessen an einem künstlichen Testclip.</sub>

- **Erkennt Selfies selbst** und wechselt weich zwischen Umgebung und Person.
- **Schaut 100 ms voraus** und fährt dadurch ruhig in Schwenks hinein.
- **Zeigt nie schwarze Ränder**, der Beschnitt ist eine feste Grenze.
- **Läuft lokal**, geschrieben in Rust. Auch die Gesichtserkennung braucht keine Cloud.

> [!NOTE]
> Version 0.1: Mit echten IRL-Aufnahmen und auf Windows-OBS ist STABIL noch nicht erprobt. Verfahren und Messwerte stehen im [Konzept](KONZEPT.md).

**Inhalt:** [Herunterladen](#herunterladen) · [OBS-Plugin](#obs-plugin) · [Streaming-Server](#auf-dem-streaming-server) · [Aufnahmetipps](#tipps-für-die-aufnahme) · [Selbst bauen](#selbst-bauen)

## Herunterladen

1. Bei GitHub anmelden und die [Builds von `main`](https://github.com/Intracy/STABIL/actions/workflows/build.yml?query=branch%3Amain) öffnen.
2. Den neuesten Lauf anklicken und unten bei **Artifacts** das eigene System wählen.
3. Entpacken. Darin liegen `stabil-obs` (Plugin) und `stabil-server` (Programm).

| System | Voraussetzung | Fertiges Paket |
|---|---|---|
| Windows | Prozessor mit AVX2 (Intel ab 2013, AMD ab 2015) | ja |
| Linux | Prozessor mit AVX2 | ja |
| macOS | Apple Silicon | steht noch aus |

Das Plugin braucht OBS ab Version 28.

## OBS-Plugin

OBS schließen und den entpackten Ordner an diese Stelle legen:

| System | Was | Wohin |
|---|---|---|
| Windows | Ordner `stabil` | `C:\ProgramData\obs-studio\plugins\` |
| macOS | `stabil.plugin` | `~/Library/Application Support/obs-studio/plugins/` |
| Linux | Ordner `stabil` | `~/.config/obs-studio/plugins/` |

macOS blockiert das Plugin beim ersten Mal, weil es nicht bei Apple beglaubigt ist. Einmal im Terminal ausführen:

```sh
xattr -dr com.apple.quarantine ~/Library/Application\ Support/obs-studio/plugins/stabil.plugin
```

**Einrichten**

1. Rechtsklick auf die Quelle mit dem Kamerabild, **Filter**, bei den Effektfiltern **+**, **STABIL Bildstabilisierung**.
2. Den Filter auf die Kameraquelle legen, nicht auf die Szene. Sonst wackeln die Overlays mit.
3. Im Filter auf **Ton dieser Quelle an die Verzögerung anpassen** klicken. Nach jeder Änderung der Vorausschau wiederholen. Kommt der Ton aus einer anderen Quelle, dort den Wert unter „Verzögerung gesamt“ als Sync-Versatz eintragen.

| Einstellung | Standard | Wirkung |
|---|---|---|
| Stabilisierung an | an | Weich ein- und ausschalten, Ausschnitt und Verzögerung bleiben gleich |
| Ruhig halten | Automatisch | Umgebung, bei großem Gesicht im Bild die Person |
| Beschnitt | 12 % | Mehr gleicht größere Bewegungen aus |
| Stärke | 65 % | Mehr ist ruhiger, folgt Schwenks aber langsamer |
| Vorausschau | 100 ms | Macht vor allem Schwenks ruhiger |

Zur Vorausschau kommen zwei Bilder für Auslesen und Messung dazu. Gesamt sind das 133 ms bei 60 fps und 167 ms bei 30 fps.

Das Plugin arbeitet in SDR. HDR-Quellen werden umgerechnet.

## Auf dem Streaming-Server

Braucht nur [FFmpeg](https://ffmpeg.org) mit SRT, keine Grafikkarte und kein OBS.

```sh
stabil live --in "srt://0.0.0.0:9000?mode=listener" --out "rtmp://127.0.0.1/live/stabil" --size 1920x1080 --fps 30
```

- `--size` und `--fps` auf die Werte der Kamera stellen.
- Bricht die Kameraverbindung ab, sendet STABIL das letzte Bild mit Stille weiter und wartet auf die Kamera. Der Stream zur Plattform bleibt so bestehen.
- Kommt kein Ton von der Kamera: `--no-audio`.
- Mit NVIDIA-Karte entlastet `--encoder h264_nvenc` den Prozessor, auf dem Mac `--encoder h264_videotoolbox`.
- `--crop`, `--strength`, `--delay` und `--subject auto|umgebung|person` entsprechen den Einstellungen in OBS.
- Bricht die Ausgabe ab, beendet sich das Programm mit Fehler. Im Dauerbetrieb also durch systemd oder Docker neu starten lassen.

**In eine eigene Kette einbauen:** `pipe` liest Rohbilder von stdin und schreibt genauso viele nach stdout.

```sh
ffmpeg -i EINGANG -f rawvideo -pix_fmt yuv420p - | stabil pipe --size 1920x1080 --fps 30 | ffmpeg -f rawvideo -pix_fmt yuv420p -s 1920x1080 -r 30 -i - AUSGANG
```

**Mit eigenen Aufnahmen testen:** links das Original im gleichen Ausschnitt, rechts stabilisiert, dazu Messwerte je Bild.

```sh
stabil file aufnahme.mp4 vergleich.mp4 --compare --report werte.csv
```

## Tipps für die Aufnahme

- Weitwinkliger filmen als gewünscht, 12 % gehen verloren.
- Kurze Belichtungszeit, 1/120 s oder kürzer. Verwischte Bilder kann keine Software retten.

## Selbst bauen

```sh
cargo test --release -p stabil-core -p stabil
cargo build --release
```

| Ordner | Inhalt |
|---|---|
| `crates/stabil-core` | Rechenkern, gemeinsam für beide Varianten |
| `crates/stabil-obs` | OBS-Plugin |
| `crates/stabil` | Eigenständiges Programm |

Die Gesichtserkennung nutzt das Modell [YuNet](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet) (MIT-Lizenz).
