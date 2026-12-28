# Writes tags.txt: the tags of AES-256-GCM from OpenSSL (package cryptography) for the texts of main.rs.
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
key = bytes(i * 7 + 1 & 255 for i in range(32)); nonce = bytes(200 - i for i in range(12))
text = bytes((i * 2654435761 & 0xffffffff) >> 24 for i in range(300))
open("tags.txt", "w").write("".join(AESGCM(key).encrypt(nonce, text[:n], text[:n % 37])[-16:].hex() + "\n" for n in range(301)))
