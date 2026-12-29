#!/usr/bin/env python3
"""Computes the exchange of `src/exchange/testdata.rs` without any code of this project.

It follows `docs/protocol.md`: SPAKE2 over edwards25519 as python-spake2 and
the crate `spake2` have it, and the confirmation of RFC 9382, section 4. It
needs nothing but Python, and is slow and leaks its secrets through time:
it is for test data alone. Run it and compare what it prints.
"""

import hashlib
import hmac

P = 2**255 - 19
L = 2**252 + 27742317777372353535851937790883648493
D = -121665 * pow(121666, P - 2, P) % P

# The points M and N of python-spake2, which `spake2` has too.
M = "15cfd18e385952982b6a8f8c7854963b58e34388c8e6dae891db756481a02312"
N = "f04f2e7eb734b2a8f8b472eaf9c3c632576ac64aea650b496a8a20ff00e583c3"


def add(a, b):
    (x1, y1), (x2, y2) = a, b
    k = D * x1 * x2 * y1 * y2 % P
    x = (x1 * y2 + x2 * y1) * pow(1 + k, P - 2, P) % P
    y = (y1 * y2 + x1 * x2) * pow(1 - k, P - 2, P) % P
    return x, y


def times(point, scalar):
    result = (0, 1)
    while scalar:
        if scalar & 1:
            result = add(result, point)
        point = add(point, point)
        scalar >>= 1
    return result


def written(point):
    x, y = point
    return (y | (x & 1) << 255).to_bytes(32, "little")


def read(octets):
    y = int.from_bytes(octets, "little")
    sign, y = y >> 255, y % 2**255
    xx = (y * y - 1) * pow(D * y * y + 1, P - 2, P) % P
    x = pow(xx, (P + 3) // 8, P)
    if (x * x - xx) % P:
        x = x * pow(2, (P - 1) // 4, P) % P
    assert (x * x - xx) % P == 0
    return (P - x if x & 1 != sign else x), y


def hkdf(secret, info, length):
    prk = hmac.digest(bytes(32), secret, "sha256")
    out = block = b""
    for i in range(1, length // 32 + 2):
        block = hmac.digest(prk, block + info + bytes([i]), "sha256")
        out += block
    return out[:length]


def sha256(octets):
    return hashlib.sha256(octets).digest()


BASE = read((4 * pow(5, P - 2, P) % P).to_bytes(32, "little"))


def exchange(code, client, host, x, y):
    """The shares of both, what they agree on, and the key it makes."""
    w = int.from_bytes(hkdf(code, b"SPAKE2 pw", 48), "big") % L
    m, n = read(bytes.fromhex(M)), read(bytes.fromhex(N))
    share_x = written(add(times(BASE, x), times(m, w)))
    share_y = written(add(times(BASE, y), times(n, w)))
    agreed = written(times(BASE, x * y % L))
    key = sha256(
        sha256(code) + sha256(client) + sha256(host) + share_x + share_y + agreed
    )
    return share_x, share_y, key


def check_against_python_spake2():
    """The asymmetric exchange in the tests of python-spake2 and `spake2`."""
    x = 2611694063369306139794446498317402240796898290761098242657700742213257926693
    y = 7002393159576182977806091886122272758628412261510164356026361256515836884383
    share_x, share_y, key = exchange(b"password", b"idA", b"idB", x, y)
    assert share_x.hex() == (
        "6fc960df73c9cf8ed7198b0c9534e2e96a5984bfc5edc023fd24dacf371f2af9"
    )
    assert share_y.hex() == (
        "354e97b88406922b1df4bea1d7870f17aed3dba7c720b313edae315b00959309"
    )
    assert key.hex() == (
        "712295de7219c675ddd31942184aa26e0a957cf216bc230d165b215047b520c1"
    )


def main():
    check_against_python_spake2()
    client = b"niquincast pairing 1 client " + bytes([0x0C]) * 32
    host = b"niquincast pairing 1 host " + bytes([0x05]) * 32
    # What the side draws at random: 64 bytes, little-endian.
    x = int.from_bytes(bytes([0x11]) * 64, "little") % L
    y = int.from_bytes(bytes([0x22]) * 64, "little") % L
    share_x, share_y, key = exchange(b"48217730", client, host, x, y)
    share_x, share_y = b"A" + share_x, b"B" + share_y
    keys = hkdf(key, b"ConfirmationKeys", 64)
    print("CLIENT_SHARE", share_x.hex())
    print("HOST_SHARE  ", share_y.hex())
    print("CLIENT_PROOF", hmac.digest(keys[:32], share_x + share_y, "sha256").hex())
    print("HOST_PROOF  ", hmac.digest(keys[32:], share_x + share_y, "sha256").hex())


if __name__ == "__main__":
    main()
