"""Run as root on a worker of the lab: sends one bare TCP acknowledgement to a public port under a caller's address and port, with numbers that fit
no connection. The machine drops it and at most acknowledges again; what is seen on the way are the addresses and ports.
usage: knock.py CALLER PORT PUBLIC PORT"""
import socket, struct, sys
caller, own, public, port = sys.argv[1], int(sys.argv[2]), sys.argv[3], int(sys.argv[4])
def summed(data): total = sum(struct.unpack(f"!{len(data) // 2}H", data)); total = (total >> 16) + (total & 0xffff); return ~(total + (total >> 16)) & 0xffff
def segment(check): return struct.pack("!HHIIBBHHH", own, port, 0, 0, 5 << 4, 0x10, 0, check, 0)
there = socket.inet_aton(caller), socket.inet_aton(public)
whole = segment(summed(b"".join(there) + struct.pack("!BBH", 0, 6, 20) + segment(0)))
with socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_RAW) as raw:
    raw.sendto(struct.pack("!BBHHHBBH4s4s", 0x45, 0, 40, 0, 0, 64, 6, 0, *there) + whole, (public, 0))
print("sent")
