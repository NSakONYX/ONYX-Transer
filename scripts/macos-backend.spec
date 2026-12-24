import os
import sys
from pathlib import Path

from PyInstaller.utils.hooks import collect_submodules, copy_metadata


scripts = Path(SPECPATH)
repo = scripts.parent
architecture, engine_path = sys.argv[1:]
identity = os.environ.get("APPLE_SIGNING_IDENTITY", "-")

data_files = []
for package in ("fastapi", "uvicorn", "cryptography"):
    data_files.extend(copy_metadata(package, recursive=True))
for package in ("httptools", "websockets", "python-dotenv", "PyYAML", "watchfiles", "uvloop"):
    data_files.extend(copy_metadata(package))

python_library = Path(sys.base_prefix) / "lib" / f"python{sys.version_info.major}.{sys.version_info.minor}"
data_files.append((str(python_library / "LICENSE.txt"), "."))

analysis = Analysis(
    [str(scripts / "desktop-entrypoint.py")],
    pathex=[str(repo)],
    datas=data_files,
    hiddenimports=collect_submodules("uvicorn"),
)
pyz = PYZ(analysis.pure)
exe = EXE(
    pyz,
    analysis.scripts,
    exclude_binaries=True,
    name="onyx-backend",
    console=True,
    target_arch=architecture,
    codesign_identity=None if identity == "-" else identity,
)
onedir = COLLECT(
    exe,
    analysis.binaries,
    analysis.datas,
    name="onyx-backend",
    upx=False,
)
# BUNDLE puts executable entries in MacOS and arranges the onedir libraries
# and data under Frameworks and Resources, including their relative links.
app = BUNDLE(
    onedir,
    [("engine", engine_path, "EXECUTABLE")],
    name="onyx-backend.app",
    bundle_identifier="app.onyxtransfer.desktop.backend",
)
