"""A single local QEMU client, simple NBD replies, private regular files only."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import errno
import os
import socket
import struct

READ, WRITE, DISCONNECT, FLUSH = range(4)
REQUEST = struct.Struct(">IHHQQI")
REPLY = struct.Struct(">IIQ")


def serve(listener, image, fault):
    connection, _ = listener.accept()
    with connection, connection.makefile("rb") as incoming, image.open("r+b", buffering=0) as disk:
        length = image.stat().st_size
        # Old-style negotiation, NBD_FLAG_HAS_FLAGS | NBD_FLAG_SEND_FLUSH.
        connection.sendall(struct.pack(">8sQQI124x", b"NBDMAGIC", 0x420281861253, length, 5))
        while header := incoming.read(REQUEST.size):
            magic, flags, command, cookie, offset, count = REQUEST.unpack(header)
            if magic != 0x25609513 or flags or offset + count > length:
                raise ValueError((magic, flags, command, offset, count))
            if command == DISCONNECT:
                return
            data = b""
            if command == WRITE:
                payload = incoming.read(count)
                if len(payload) != count:
                    raise EOFError("short write request")
            disk.seek(offset)
            error = 0
            if fault(command, offset, count):
                error = errno.EIO
            elif command == READ:
                data = disk.read(count)
            elif command == WRITE:
                if disk.write(payload) != count:
                    raise OSError("short disk write")
            elif command == FLUSH:
                os.fsync(disk.fileno())
            else:
                raise ValueError(f"unsupported NBD request {command}")
            connection.sendall(REPLY.pack(0x67446698, error, cookie) + data)


@contextmanager
def backend(image, fault):
    """Run until the VM disconnects. Propagate backend failures to the test runner."""
    path = image.with_suffix(".sock")
    path.unlink(missing_ok=True)
    with socket.socket(socket.AF_UNIX) as listener, ThreadPoolExecutor(1) as workers:
        listener.settimeout(10)
        listener.bind(str(path))
        listener.listen()
        task = workers.submit(serve, listener, image, fault)
        try:
            yield f"nbd:unix:{path}"
        finally:
            task.result(timeout=12)
