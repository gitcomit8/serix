#!/usr/bin/env python3
"""Build a disposable IP test image and run it. Peers bind only to loopback."""
import argparse
import io
import paramiko
import threading
import ssl
import os
import socket
import re
import subprocess
import tempfile
import time
from pathlib import Path


def transfer(listener, path, mode):
    conn, _ = listener.accept()
    with conn:
        conn.settimeout(3)
        if conn.recv(3, socket.MSG_WAITALL) != mode:
            raise RuntimeError("wrong transfer request")
        conn.sendall(path.read_bytes()[:2051 if mode == b"cut" else 16384])
        conn.shutdown(socket.SHUT_WR)


def certificates(tmp):
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization as ser
    from cryptography.hazmat.primitives.asymmetric import ec
    from datetime import datetime, timedelta, timezone

    now = datetime.now(timezone.utc)
    root = ec.generate_private_key(ec.SECP256R1())
    key = ec.generate_private_key(ec.SECP256R1())
    issuer = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, "Serix test CA")])
    for kind in ("ca", "valid", "expired", "untrusted"):
        is_ca = kind == "ca"
        name = "Serix test CA" if is_ca else "serix.test"
        private = root if is_ca else key
        signer = ec.generate_private_key(ec.SECP256R1()) if kind == "untrusted" else root
        until = now + timedelta(days=-1 if kind == "expired" else 1)
        subject = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, name)])
        cert = (x509.CertificateBuilder().subject_name(subject).issuer_name(issuer)
                .public_key(private.public_key()).serial_number(x509.random_serial_number())
                .not_valid_before(now - timedelta(days=2)).not_valid_after(until)
                .add_extension(x509.BasicConstraints(ca=is_ca, path_length=None), critical=True)
                .add_extension(x509.SubjectAlternativeName([x509.DNSName(name)]), critical=False)
                .sign(signer, hashes.SHA256()))
        if is_ca:
            (tmp / "ca.der").write_bytes(cert.public_bytes(ser.Encoding.DER))
        else:
            (tmp / (kind + ".pem")).write_bytes(cert.public_bytes(ser.Encoding.PEM))
    (tmp / "key.pem").write_bytes(key.private_bytes(ser.Encoding.PEM, ser.PrivateFormat.PKCS8,
                                                   ser.NoEncryption()))
    contexts = []
    for kind in ("valid", "valid", "expired", "untrusted"):
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.minimum_version = ssl.TLSVersion.TLSv1_3
        ctx.set_ecdh_curve("prime256v1")
        ctx.load_cert_chain(tmp / (kind + ".pem"), tmp / "key.pem")
        ctx.num_tickets = 0
        contexts.append(ctx)
    return contexts


def serve_tls(listener, contexts):
    for i, ctx in enumerate(contexts):
        valid = i == 0
        conn, _ = listener.accept()
        with conn:
            conn.settimeout(10)
            try:
                with ctx.wrap_socket(conn, server_side=True) as tls:
                    if not valid or tls.recv(5) != b"hello":
                        raise RuntimeError("unexpected TLS acceptance or data")
                    tls.sendall(b"world")
            except (ssl.SSLError, ConnectionResetError):
                if valid:
                    raise


def ssh_key(path=None):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    from cryptography.hazmat.primitives import serialization as ser

    key = Ed25519PrivateKey.generate()
    if path:
        path.write_bytes(key.public_key().public_bytes_raw())
    pem = key.private_bytes(ser.Encoding.PEM, ser.PrivateFormat.OpenSSH, ser.NoEncryption())
    return paramiko.Ed25519Key.from_private_key(io.StringIO(pem.decode()))


class Fixture(paramiko.ServerInterface):
    requested = False

    def check_auth_none(self, username):
        self.requested = True
        return paramiko.AUTH_SUCCESSFUL if username == "fixture" else paramiko.AUTH_FAILED


def serve_ssh(listener, pinned):
    for i, key in enumerate((pinned, ssh_key())):
        conn, _ = listener.accept()
        with conn, paramiko.Transport(conn) as transport:
            server = Fixture()
            transport.add_server_key(key)
            try:
                transport.start_server(server=server, event=threading.Event())
            except (EOFError, paramiko.SSHException):
                if i == 0:
                    raise
            end = time.monotonic() + 8
            while transport.is_active() and time.monotonic() < end:
                time.sleep(.02)
            if server.requested != (i == 0):
                raise RuntimeError("unexpected SSH authentication request")


def run(args, cpu, ctx, pinned):
    with tempfile.TemporaryDirectory() as tmp, socket.socket(type=socket.SOCK_DGRAM) as udp, socket.socket() as tcp:
        log = Path(tmp) / "serial"
        log.touch()
        path = Path(tmp) / "fixture.bin"
        path.write_bytes(bytes(i % 251 for i in range(16384)))
        tcp.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        tcp.bind(("127.0.0.1", 24532))
        tcp.listen()
        tcp.settimeout(8)
        udp.bind(("127.0.0.1", 24531))
        udp.settimeout(.1)
        cmd = ["qemu-system-x86_64", "-machine", "q35,accel=tcg", "-cpu", "max,family=25",
               "-m", "4G", "-smp", str(cpu), "-display", "none", "-no-reboot",
               "-serial", f"file:{log}", "-cdrom", args.iso, "-netdev", "user,id=n",
               "-monitor", "stdio", "-device", "virtio-net-pci,id=nic,disable-legacy=on,netdev=n"]
        if args.ovmf:
            cmd += ["-drive", f"if=pflash,format=raw,readonly=on,file={args.ovmf}"]
        proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
        try:
            end = time.monotonic() + 75
            sample = 0
            seen = 0
            changes = [("disconnect", "off"), ("reconnect", "on")]
            names = []
            while time.monotonic() < end and proc.poll() is None:
                text = log.read_text(errors="replace")
                if "recovery kshell" in text or "panic" in text.lower() or "[netcheck] failure" in text:
                    break
                if changes and f"[netcheck] {changes[0][0]}" in text:
                    _, state = changes.pop(0)
                    proc.stdin.write(f"set_link nic {state}\n".encode())
                    proc.stdin.flush()
                if "rsh>" in text:
                    if not changes and seen == 2 and names == ["serix", "silent", "silent", "serix"] and "[init] network checks passed" in text and "[netcheck] denied" in text:
                        stamp = re.search(r"\[netcheck\] wall (\d+)", text)
                        if not stamp or not 0 <= int(stamp[1]) - sample < 1000:
                            raise RuntimeError("wall time outside tolerance")
                        print(f"PASS {cpu} CPU socket access, DHCP, UDP, DNS, TCP, SNTP, TLS, SSH and link recovery", flush=True)
                        return
                    break
                try:
                    data, peer = udp.recvfrom(2048)
                except TimeoutError:
                    continue
                if len(data) == 48 and data[0] == 0x23:
                    sample = time.time_ns() // 1000000
                    stamp = ((sample << 32) // 1000 + (2208988800 << 32)) % (1 << 64)
                    reply = bytearray(48)
                    reply[:2] = b"\x24\x02"
                    reply[40:] = stamp.to_bytes(8, "big")
                    udp.sendto(reply, peer)
                    reply[24:32] = data[40:]
                    udp.sendto(reply, peer)
                    serve_tls(tcp, ctx)
                    serve_ssh(tcp, pinned)
                    continue
                if data[12:] in (b"\x05serix\x04test\0\0\1\0\1", b"\x06silent\x04test\0\0\1\0\1"):
                    name = data[13:13 + data[12]].decode()
                    names.append(name)
                    if name == "serix":
                        reply = data[:2] + bytes.fromhex("8180 0001 0001 0000 0000") + data[12:]
                        reply += bytes.fromhex("c00c 0001 0001 0000003c 0004 0a000202")
                        udp.sendto(reply, peer)
                        if len(names) == 4:
                            transfer(tcp, path, b"cut")
                            transfer(tcp, path, b"get")
                    continue
                if data != b"Serix UDP":
                    raise RuntimeError("incorrect UDP data")
                udp.sendto(b"UDP reply", peer)
                seen += 1
            raise RuntimeError(log.read_text(errors="replace")[-1500:])
        except Exception:
            time.sleep(.4)
            print(log.read_text(errors="replace")[-2200:])
            raise
        finally:
            proc.kill()
            proc.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()

    parser.add_argument("--ovmf")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        ctx = certificates(root)
        pinned = ssh_key(root / "host.pub")
        args.iso = str(root / "test.iso")
        subprocess.run(["make", "iso", "ISO=" + args.iso, "ISO_ROOT=" + str(root / "stage")],
                       env=dict(os.environ, SERIX_TEST_IP="1", SERIX_TEST_CA=str(root / "ca.der"),
                                SERIX_TEST_SSH=str(root / "host.pub")),
                       check=True)
        for cpu in (1, 4):
            run(args, cpu, ctx, pinned)
