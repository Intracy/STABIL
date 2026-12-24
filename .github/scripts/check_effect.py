"""Übersetzt den OBS-Shader mit dem Windows-Compiler, so wie OBS es beim Laden tut."""
import glob, pathlib, re, subprocess, sys, tempfile

src = pathlib.Path("crates/stabil-obs/src/stabil.effect").read_text(encoding="utf-8")
src = src[: src.index("technique Draw")]
src = re.sub(r"\bsampler_state\s+(\w+)\s*\{.*?\};", r"SamplerState \1 : register(s0);", src, flags=re.S)
src = re.sub(r"\btexture2d\b", "Texture2D", src).replace("uniform Texture2D", "Texture2D")
src = re.sub(r"\bPOSITION\b", "SV_Position", src).replace("TARGET", "SV_TARGET")
fxc = sorted(glob.glob(r"C:\Program Files (x86)\Windows Kits\10\bin\*\x64\fxc.exe"))[-1]
file = pathlib.Path(tempfile.mkdtemp()) / "stabil.hlsl"
file.write_text(src, encoding="ascii", errors="ignore")
for profile, entry in (("vs_4_0", "VSDefault"), ("ps_4_0", "PSStabil"), ("ps_4_0", "PSLuma")):
    print(entry, flush=True)
    if subprocess.run([fxc, "/nologo", "/T", profile, "/E", entry, "/Fo", "NUL", str(file)]).returncode:
        sys.exit(1)
