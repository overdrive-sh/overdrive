import os, mmap, sys, hashlib
dev = sys.argv[1]
n = 16 * 512
fd = os.open(dev, os.O_RDONLY | os.O_DIRECT)   # direct I/O, no page cache
buf = mmap.mmap(-1, n)                          # page-aligned buffer, required by O_DIRECT
got = os.preadv(fd, [buf], 0)
os.close(fd)
data = bytes(buf[:got])
print("O_DIRECT pread bytes:", got)
for i in range(0, got, 512):
    sec = data[i:i+512]
    txt = sec.rstrip(b"\0").decode("ascii", "replace")
    if txt:
        print("sector %d: %s" % (i // 512, txt))
        print("sector %d sha256: %s" % (i // 512, hashlib.sha256(sec).hexdigest()))
print("note_count:", sum(1 for i in range(0, got, 512) if data[i:i+15] == b"OVD-VOLUME-NOTE"))
