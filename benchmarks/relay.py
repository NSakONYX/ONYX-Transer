import select
import socket
import threading


class CutRelay:
    """Close the first TCP connection after an upload budget. Forward TLS as opaque bytes."""

    def __init__(self, address, budget):
        host, port = address.rsplit(":", 1)
        self.target = (host, int(port))
        self.budget = budget
        self.cut = threading.Event()
        self.stop = threading.Event()
        self.listener = socket.socket()
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen(1)
        self.listener.settimeout(0.2)
        self.address = f"127.0.0.1:{self.listener.getsockname()[1]}"
        self.error = None

    def __enter__(self):
        self.worker = threading.Thread(target=self.run, daemon=True)
        self.worker.start()
        return self

    def __exit__(self, *exc):
        self.stop.set()
        self.worker.join(timeout=12)
        self.listener.close()

    def run(self):
        try:
            while not self.stop.is_set():
                try:
                    sender, _ = self.listener.accept()
                except socket.timeout:
                    continue
                with sender, socket.create_connection(self.target, timeout=5) as receiver:
                    sender.settimeout(5)
                    self.forward(sender, receiver)
        except OSError as error:
            if not self.stop.is_set():
                self.error = error

    def forward(self, sender, receiver):
        remaining = None if self.cut.is_set() else self.budget
        peers = {sender: receiver, receiver: sender}
        while not self.stop.is_set():
            readable, _, _ = select.select(list(peers), [], [], 0.1)
            for source in readable:
                limit = min(65536, remaining) if source is sender and remaining is not None else 65536
                data = source.recv(limit)
                if not data:
                    return
                peers[source].sendall(data)
                if source is sender and remaining is not None:
                    remaining -= len(data)
                    if remaining == 0:
                        self.cut.set()
                        return
