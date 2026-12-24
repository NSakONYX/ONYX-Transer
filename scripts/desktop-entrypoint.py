import asyncio

from backend.desktop import serve


if __name__ == "__main__":
    raise SystemExit(asyncio.run(serve()))
