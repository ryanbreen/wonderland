"""An HTTPS server for both curls: files from memory, HTTP/1.1, the same cipher for each client."""
import socket
import ssl
import sys
import threading

cert, key, log, *files = sys.argv[1:]
content = {}
for name in files:
    with open(name, "rb") as f:
        content["/" + name] = f.read()
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.options |= ssl.OP_CIPHER_SERVER_PREFERENCE
context.set_alpn_protocols(["http/1.1"])
context.load_cert_chain(cert, key)


def serve(raw):
    try:
        with context.wrap_socket(raw, server_side=True) as conn:
            request = b""
            while b"\r\n\r\n" not in request:
                more = conn.recv(65536)
                if not more:
                    return
                request += more
            body = content[request.split(b" ")[1].decode()]
            conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n"
                         b"Content-Length: %d\r\nConnection: close\r\n\r\n" % len(body))
            view = memoryview(body)
            for at in range(0, len(body), 1 << 18):
                conn.sendall(view[at:at + (1 << 18)])
            with open(log, "a") as f:
                f.write(f"{conn.version()} {conn.cipher()[0]}\n")
    except OSError as error:
        with open(log, "a") as f:
            f.write(f"error {error}\n")


listener = socket.create_server(("127.0.0.1", 4433), backlog=64)
print("ready", flush=True)
while True:
    raw, _ = listener.accept()
    raw.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    threading.Thread(target=serve, args=(raw,), daemon=True).start()
