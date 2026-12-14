import ipaddress
import os


def pigpio_target():
    host = os.environ.get("PIGPIO_ADDR", "").strip() or None
    raw_port = os.environ.get("PIGPIO_PORT", "").strip()
    port = int(raw_port) if raw_port else None
    if port is not None and not 1 <= port <= 65535:
        raise ValueError("PIGPIO_PORT must be between 1 and 65535")
    return host, port


def uses_remote_pigpio():
    host, _ = pigpio_target()
    if host is None or host.lower() == "localhost":
        return False
    try:
        return not ipaddress.ip_address(host).is_loopback
    except ValueError:
        return True


def connect_pigpio(pigpio):
    host, port = pigpio_target()
    if host is None and port is None:
        return pigpio.pi()
    return pigpio.pi(host, port)
