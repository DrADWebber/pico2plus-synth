#!/usr/bin/env python3
# Copyright (c) 2026 A D Webber
# SPDX-License-Identifier: MIT OR Apache-2.0
"""SF2 -> SF3 (MuseScore's layout) for pico2plus-synth's built-in sounds (PLAN M10.7, DECISIONS D-30).

    python3 -I dev/sf2-to-sf3.py IN.sf2 OUT.sf3 [--quality Q] [--tmp DIR] [--comment TEXT]

Each sample becomes one Ogg Vorbis stream (mono, at its own rate) in `smpl`; its header's start and end are byte
offsets into `smpl`, its loop is counted in frames from the sample's start, its type gets bit 0x10, and `ifil` says
3.1: what `synth_core::sf2` reads (SPEC §16.14). Presets, instruments, zones and generators (`pdta`) are copied
unchanged, except for the sample headers. Headers sharing one sample range share one stream.

The encoder is libvorbisenc through libsndfile (ctypes, no Python packages): both are on most Linux systems
(`libsndfile1`). Q is libsndfile's VBR quality, 0.0 (smallest) .. 1.0 (best); the default 0.5 is Vorbis q ~5.
Nothing in IN is changed. Temporary files go in --tmp (default: OUT's folder).
"""
import ctypes
import ctypes.util
import os
import struct
import sys

SF_FORMAT_OGG = 0x200000
SF_FORMAT_VORBIS = 0x0060
SFM_WRITE = 0x20
SFC_SET_VBR_ENCODING_QUALITY = 0x1300
SAMPLE_VORBIS = 0x10


class SfInfo(ctypes.Structure):
    _fields_ = [
        ("frames", ctypes.c_int64),
        ("samplerate", ctypes.c_int),
        ("channels", ctypes.c_int),
        ("format", ctypes.c_int),
        ("sections", ctypes.c_int),
        ("seekable", ctypes.c_int),
    ]


def libsndfile():
    name = ctypes.util.find_library("sndfile") or "libsndfile.so.1"
    try:
        lib = ctypes.CDLL(name)
    except OSError as e:
        sys.exit(f"sf2-to-sf3: libsndfile not found ({e}); install libsndfile1 (it brings libvorbisenc)")
    lib.sf_open.restype = ctypes.c_void_p
    lib.sf_open.argtypes = [ctypes.c_char_p, ctypes.c_int, ctypes.POINTER(SfInfo)]
    lib.sf_command.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p, ctypes.c_int]
    lib.sf_write_short.restype = ctypes.c_int64
    lib.sf_write_short.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_int64]
    lib.sf_close.argtypes = [ctypes.c_void_p]
    lib.sf_strerror.restype = ctypes.c_char_p
    lib.sf_strerror.argtypes = [ctypes.c_void_p]
    return lib


def encode(lib, pcm: bytes, rate: int, quality: float, tmp: str) -> bytes:
    """Mono 16-bit little-endian PCM -> one Ogg Vorbis stream (bytes)."""
    info = SfInfo(0, rate, 1, SF_FORMAT_OGG | SF_FORMAT_VORBIS, 0, 0)
    f = lib.sf_open(tmp.encode(), SFM_WRITE, ctypes.byref(info))
    if not f:
        raise RuntimeError(f"libsndfile: {lib.sf_strerror(None).decode()} (rate {rate})")
    q = ctypes.c_double(quality)
    lib.sf_command(f, SFC_SET_VBR_ENCODING_QUALITY, ctypes.byref(q), ctypes.sizeof(q))
    frames = len(pcm) // 2
    buf = ctypes.create_string_buffer(pcm, len(pcm))
    if lib.sf_write_short(f, buf, frames) != frames:
        lib.sf_close(f)
        raise RuntimeError("libsndfile: short write")
    lib.sf_close(f)
    with open(tmp, "rb") as h:
        data = h.read()
    os.remove(tmp)
    return data


def chunks(b: bytes, at: int, end: int):
    while at + 8 <= end:
        cid = b[at:at + 4]
        n = struct.unpack_from("<I", b, at + 4)[0]
        yield cid, at + 8, n
        at += 8 + n + (n & 1)


def chunk(cid: bytes, body: bytes) -> bytes:
    return cid + struct.pack("<I", len(body)) + body + (b"\0" if len(body) & 1 else b"")


def main(argv):
    args = list(argv)
    quality, tmp_dir, comment = 0.5, None, None
    for flag in ("--quality", "--tmp", "--comment"):
        if flag in args:
            i = args.index(flag)
            if i + 1 >= len(args):
                sys.exit(f"sf2-to-sf3: {flag} needs a value")
            value = args[i + 1]
            del args[i:i + 2]
            if flag == "--quality":
                quality = float(value)
            elif flag == "--tmp":
                tmp_dir = value
            else:
                comment = value
    if len(args) != 2 or not 0.0 <= quality <= 1.0:
        sys.exit(__doc__.strip().splitlines()[2])
    src, dst = args
    d = open(src, "rb").read()
    if d[:4] != b"RIFF" or d[8:12] != b"sfbk":
        sys.exit(f"sf2-to-sf3: {src} is not a SoundFont")
    info, smpl, pdta = [], None, None
    for cid, at, n in chunks(d, 12, min(len(d), 8 + struct.unpack_from("<I", d, 4)[0])):
        kind = d[at:at + 4]
        if cid != b"LIST":
            continue
        for c2, a2, n2 in chunks(d, at + 4, at + n):
            if kind == b"INFO":
                info.append((c2, d[a2:a2 + n2]))
            elif kind == b"sdta" and c2 == b"smpl":
                smpl = d[a2:a2 + n2]
            elif kind == b"pdta":
                pdta = pdta or []
                pdta.append((c2, bytearray(d[a2:a2 + n2])))
    if smpl is None or pdta is None:
        sys.exit(f"sf2-to-sf3: {src} has no smpl or pdta")
    shdr = next((b for c, b in pdta if c == b"shdr"), None)
    if shdr is None or len(shdr) % 46:
        sys.exit(f"sf2-to-sf3: {src} has no proper shdr")
    if any(st & SAMPLE_VORBIS for st in (struct.unpack_from("<H", shdr, i * 46 + 44)[0] for i in range(len(shdr) // 46))):
        sys.exit(f"sf2-to-sf3: {src} is already an SF3")
    lib = libsndfile()
    tmp = os.path.join(tmp_dir or os.path.dirname(os.path.abspath(dst)), ".sf2-to-sf3.tmp.ogg")
    out = bytearray()
    streams = {}  # (start, end, rate) -> (offset, length)
    count = len(shdr) // 46
    pcm_bytes = 0
    for i in range(count - 1):  # the last header is the terminal EOS
        at = i * 46
        start, end, ls, le, rate, _pitch, _corr, _link, stype = struct.unpack_from("<IIIIIBbHH", shdr, at + 20)
        if stype & 0x8000:
            sys.exit(f"sf2-to-sf3: sample {i} is a ROM sample")
        if end <= start or end * 2 > len(smpl):
            # An empty or broken header: an empty stream place (no zone should play it).
            struct.pack_into("<IIII", shdr, at + 20, len(out), len(out), 0, 0)
            continue
        key = (start, end, rate)
        if key not in streams:
            ogg = encode(lib, smpl[start * 2:end * 2], max(rate, 1), quality, tmp)
            streams[key] = (len(out), len(ogg))
            out += ogg
            pcm_bytes += (end - start) * 2
        off, n = streams[key]
        loop_s = min(max(ls - start, 0), end - start) if ls >= start else 0
        loop_e = min(max(le - start, 0), end - start) if le >= start else 0
        struct.pack_into("<IIIII", shdr, at + 20, off, off + n, loop_s, loop_e, rate)
        struct.pack_into("<H", shdr, at + 44, stype | SAMPLE_VORBIS)
    # The terminal header: zeros past the name, as the specification has it.
    struct.pack_into("<IIIII", shdr, (count - 1) * 46 + 20, 0, 0, 0, 0, 0)
    new_info = []
    for c, b in info:
        if c == b"ifil":
            b = struct.pack("<HH", 3, 1)
        if c == b"ICMT" and comment:
            continue
        new_info.append((c, b))
    if comment:
        new_info.append((b"ICMT", comment.encode() + b"\0"))
    body = b"sfbk"
    body += chunk(b"LIST", b"INFO" + b"".join(chunk(c, b) for c, b in new_info))
    body += chunk(b"LIST", b"sdta" + chunk(b"smpl", bytes(out)))
    body += chunk(b"LIST", b"pdta" + b"".join(chunk(c, bytes(b)) for c, b in pdta))
    with open(dst, "wb") as h:
        h.write(b"RIFF" + struct.pack("<I", len(body)) + body)
    print(
        f"sf2-to-sf3: {os.path.basename(src)} {len(d) / 1e6:.2f} MB -> {os.path.basename(dst)} "
        f"{(8 + len(body)) / 1e6:.2f} MB ({count - 1} sample headers, {len(streams)} streams, "
        f"{pcm_bytes / 1e6:.2f} MB of PCM as {len(out) / 1e6:.2f} MB of Ogg Vorbis, quality {quality})"
    )


if __name__ == "__main__":
    main(sys.argv[1:])
