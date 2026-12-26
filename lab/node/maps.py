"""Run as root on a server of the lab: shows, puts or deletes the connections in two pinned maps of virtax's packet programs.
VIRTAX_ENTERED (ingress node: the public address a connection came to) and VIRTAX_FLOWS (worker: the ingress node it came by).
usage: maps.py show | maps.py put MAP KEY VALUE | maps.py delete MAP KEY      keys and values in hex"""
import ctypes, json, os, socket, struct, sys
LOOKUP, UPDATE, DELETE, NEXT, GET = 1, 2, 3, 4, 7
SIZES = {"VIRTAX_ENTERED": 8, "VIRTAX_FLOWS": 4}
libc = ctypes.CDLL(None, use_errno=True)
def bpf(command, attributes):
    room = ctypes.create_string_buffer(attributes.ljust(120, b"\0"), 120)
    return libc.syscall(ctypes.c_long(321), ctypes.c_long(command), room, ctypes.c_long(120))
def opened(name):
    path = ctypes.create_string_buffer(f"/sys/fs/bpf/virtax-net/{name}".encode()); return bpf(GET, struct.pack("QII", ctypes.addressof(path), 0, 0))
def element(command, fd, key, value):
    return bpf(command, struct.pack("IIQQQ", fd, 0, ctypes.addressof(key) if key else 0, ctypes.addressof(value) if value else 0, 0))
def end(address, port): return f"{socket.inet_ntoa(address)}:{int.from_bytes(port, 'big')}"
def show(name):
    fd = opened(name)
    if fd < 0: return f"not here: {os.strerror(ctypes.get_errno())}"
    found, key, following = {}, None, ctypes.create_string_buffer(16)
    while element(NEXT, fd, key, following) == 0:
        key = ctypes.create_string_buffer(following.raw, 16); value = ctypes.create_string_buffer(SIZES[name])
        if element(LOOKUP, fd, key, value) == 0:
            k, v = key.raw, value.raw; found[f"{end(k[4:8], k[10:12])} > {end(k[:4], k[8:10])}"] = end(v[:4], v[4:6]) if len(v) == 8 else socket.inet_ntoa(v)
    return found
if sys.argv[1] == "show": print(json.dumps({name: show(name) for name in SIZES}))
else:
    fd = opened(sys.argv[2]); key = ctypes.create_string_buffer(bytes.fromhex(sys.argv[3]), 16)
    if sys.argv[1] == "put": done = element(UPDATE, fd, key, ctypes.create_string_buffer(bytes.fromhex(sys.argv[4]), SIZES[sys.argv[2]]))
    else: done = element(DELETE, fd, key, None)
    print("done" if done == 0 else os.strerror(ctypes.get_errno()))
