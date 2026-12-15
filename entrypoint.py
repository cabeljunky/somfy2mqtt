import os
import sys


config = os.environ.get("CONFIG") or "/opt/somfy/config/operateShutters.conf"
os.execv(
    sys.executable,
    [
        sys.executable,
        "/opt/somfy/operateShutters.py",
        "-c",
        config,
        "-a",
        "-m",
    ],
)
