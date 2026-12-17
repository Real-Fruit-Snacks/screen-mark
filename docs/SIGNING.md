# Signed Captures

A capture you save can carry a signature: a small record of what the file shows, signed with a key made on your computer. Anyone who has the file can then check that it hasn't changed since you saved it, with `screen-mark verify` or, using the format below, without screen-mark at all.

Signing is off until you turn it on with *Sign the files I save* in Settings › Capture (`sign_saved_captures = true` in [config.toml](CONFIGURATION.md)).

**Every signed file carries the same public key, so anyone who sees two of your signed files can tell they came from the same computer.** Leave signing off for files you don't want linked to each other. Turning it off doesn't unlink the files you have already shared.

## What a signature proves

It proves that the file's pixels, and the record that goes with them, are exactly what one key signed. It doesn't prove who holds that key, that the screen really looked like that, or that the clock was right. A signature from a key you don't know only says the file is intact since someone signed it; it tells you who it came from once the sender gives you their key's fingerprint some other way (in person, on a call, in a message you already trust) and you mark it as known.

## What gets signed

Only files you save, and only while signing is on:

- *Save* in the capture overlay (`Ctrl+S`), through the save dialog or straight to the save folder.
- The one-press screenshot and the last region again (`Ctrl+PrintScreen`, `Shift+PrintScreen`), and every copy when *Save a file every time I copy* is on.
- *Save as...* in History.
- `screen-mark capture --save out.png`.

Nothing else is signed: not the clipboard (it can't hold a signature), and not Pin, OCR, Upload or the file Send hands to your command. The copy History keeps of a saved capture is the saved file, signature and all; of one that was only copied, it is unsigned.

The format decides where the signature goes:

| Format | Signature |
|---|---|
| PNG | Inside the file, in an `iTXt` chunk named `screen-mark-signature` |
| WebP, BMP | In a file beside it: `shot.webp` is signed by `shot.webp.screen-mark-signature.json`. Keep the two together and rename both |
| JPEG | None. JPEG is lossy and programs decode it to slightly different pixels, so it saves unsigned and the popup says so |

When signing is on and a file can't be signed, it is saved anyway and the popup says *not signed* and why. Saving over a signed WebP or BMP without a signature removes the old file beside it, so a stale signature never vouches for new pixels.

## What the record holds

The signed record (the manifest) says:

- the SHA-256 of the image's pixels, as saved, and its width and height;
- where it came from: the screen, an image opened in the editor, or History;
- the crop: which part of the captured screen or the opened image was saved;
- the marks as drawn: each arrow, box, text and so on, with its position, size and colour;
- when it was saved (UTC) and which version of screen-mark saved it.

It holds no names, file paths or window titles, and never anything from before the marks were drawn: no digest of the clean screenshot, nothing under a Redact box. It lists exactly the marks History keeps editable. Marks drawn into the picture under a Redact box, and marks the crop cut through, are only counted. *Save as...* in History has only the finished picture, so its record says the marks and the crop were not recorded.

## Checking a file

```
screen-mark verify shot.png
```

prints the key's fingerprint and one of four answers:

| First line | Exit code | Means |
|---|---|---|
| `[ok] Valid, from a key you marked as known.` | 0 | Unchanged since that key signed it, and you marked the key as known |
| `[!] Valid, from an unknown key.` | 4 | Unchanged since that key signed it; nothing says whose key it is |
| `[x] Signature invalid: ...` | 3 | The pixels or the record changed, or the signature is damaged |
| `[i] Unsigned: ...` | 5 | No signature: never signed, a JPEG, a PNG another program saved without its chunk, or a WebP or BMP without the file beside it |

Exit code 1 means a file couldn't be read or written, and 2 that the command itself was wrong. A valid file also gets the time, the version, the image's size and source, the crop and the marks by kind:

```
[!] Valid, from an unknown key.
    Key fingerprint: 19c2d585dafc0801a2a4276adc168975f0299ea407b863e3d717fd8da228383f
    Signed 2026-12-17T04:12:29Z by Screen Mark 2.5.1
    Image: 640 x 400, captured from the screen
    Crop: 640 x 400 at 312, 180 of 1920 x 1080
    Marks: 2 (1 redact, 1 arrow)
    This proves the file is exactly what that key signed, not who holds it.
    If the sender gave you this fingerprint: screen-mark verify --trust 19c2d585dafc0801a2a4276adc168975f0299ea407b863e3d717fd8da228383f
```

Once the sender has told you their fingerprint, mark it as known:

```
screen-mark verify --trust 19c2d585dafc0801a2a4276adc168975f0299ea407b863e3d717fd8da228383f
screen-mark verify --untrust 19c2d585dafc0801a2a4276adc168975f0299ea407b863e3d717fd8da228383f   # forget it again
```

Spaces, colons and dashes in a fingerprint are ignored. The list is `trusted-keys.txt` in the local data folder, one fingerprint a line, `#` for comments.

To give someone your own fingerprint, run `screen-mark verify` on a file you signed: the line *This is the key Screen Mark on this computer signs with* marks it.

## Your key

The key is made the first time a file is signed, and kept in the local data folder, never a roaming profile:

- Windows: `%LocalAppData%\screen-mark\signing-key.pk8`
- Linux: `~/.local/share/screen-mark/signing-key.pk8`
- or `signing-key.pk8` in `SCREEN_MARK_HOME`.

Only your account can read it (on Linux it is mode 600; on Windows its permissions give its owner alone access and inherit nothing from the folder). Two copies of screen-mark signing at the same moment end up with the same key. It is separate from the keys that sign screen-mark's releases and has nothing to do with updates.

Anyone who copies the key file can sign as you. To keep your key on a new computer, copy the file there; to start afresh, so new files can't be linked to the old ones, move it away and the next signed save makes a new one. A damaged key file is reported, never replaced: move it away to get a new one.

## The format

Everything is UTF-8 JSON.

**The signature** (the PNG chunk's text, or the file beside a WebP or BMP):

```json
{"format":"screen-mark-signature/1","algorithm":"ed25519","public_key":"FDy5QAQRTxkgcleybJX2m7AspdDpUFBTNJB1a3rt6tk=","manifest":"{\"format\":\"screen-mark-manifest/1\", ...}","signature":"r+wqc+MTZByXbgAV/2tg9Ok9ecX+s1fnk2wctrraYmAtfaHQPNHyu3o8o+0M9twhOWT39m1KljcU9Jw6jIQeAQ=="}
```

| Field | Holds |
|---|---|
| `format` | `screen-mark-signature/1` |
| `algorithm` | `ed25519` |
| `public_key` | The raw 32-byte Ed25519 public key, standard base64 |
| `manifest` | The manifest, as a JSON string |
| `signature` | The 64-byte Ed25519 signature of the manifest string's UTF-8 bytes, exactly as stored, standard base64 |

The signature covers the manifest's bytes as they are, so a checker never has to rebuild them: check the signature over the string, then read the string as JSON.

**The key's fingerprint** is the SHA-256 of the raw 32-byte public key, written as 64 lowercase hex digits.

**The manifest:**

```json
{"format":"screen-mark-manifest/1","app_version":"2.5.1","time":"2026-12-17T04:12:29Z",
 "image":{"width":640,"height":400,"sha256":"8954976d..."},"source":"screen",
 "crop":{"x":312,"y":180,"width":640,"height":400,"source_width":1920,"source_height":1080},
 "marks":[{"kind":"redact","top_left":{"x":10.0,"y":10.0},"size":{"width":8.0,"height":6.0},"color":{"r":0.0,"g":0.0,"b":0.0,"a":1.0}}, ...],
 "unlisted_marks":0}
```

| Field | Holds |
|---|---|
| `format` | `screen-mark-manifest/1` |
| `app_version` | The version of screen-mark that saved the file |
| `time` | When it was saved, UTC, `YYYY-MM-DDTHH:MM:SSZ` |
| `image` | `width` and `height` in pixels, and `sha256`: the pixel digest below, 64 lowercase hex digits |
| `source` | `screen` (captured from the screen), `image` (an image file, the clipboard's image or a History entry opened in the editor), or `history` (saved with *Save as...* in History) |
| `crop` | The saved area of the captured screen or the opened image, in its pixels: `x`, `y`, `width`, `height`, and that screen's or image's `source_width` and `source_height`. `null`: not recorded |
| `marks` | The marks as drawn, in drawing order, in the saved image's pixels from its top left corner. `[]`: none. `null`: not recorded |
| `unlisted_marks` | How many marks are drawn into the picture but not listed: under a Redact box, or cut by the crop |

Each mark has a `kind` (`arrow`, `rectangle`, `ellipse`, `rounded_rect`, `line`, `pencil`, `text`, `step_marker`, `highlight`, `spotlight`, `pixelate`, `measurement` or `redact`) and that kind's fields: points as `{"x","y"}`, sizes as `{"width","height"}`, colours as `{"r","g","b","a"}` from 0 to 1, plus `thickness`, `style` (`outline`, `dashed`, `filled`), `text`, `font_size`, `number` and so on. A checker should accept fields and kinds it doesn't know; screen-mark does.

**The pixel digest** is the SHA-256 of the image decoded to 8-bit RGBA: rows from the top, pixels from the left, four bytes each (red, green, blue, alpha), with straight (not premultiplied) alpha and nothing between rows. It is taken from the pixels as saved, so decoding the file must give them back exactly; PNG, lossless WebP and 32-bit BMP do. A decoder that drops a BMP's alpha channel gives different bytes for an image with transparency.

**In a PNG** the chunk is `iTXt` with the keyword `screen-mark-signature`, uncompressed, no language tag. A program that recompresses the chunk's text keeps the signature valid; one that drops unknown chunks, as many image editors do, leaves the file unsigned. A PNG with two such chunks is reported as invalid.

## Checking without screen-mark

1. Find the signature: in a PNG, the `iTXt` chunk named `screen-mark-signature` (decompress its text if its compression flag is 1); for a WebP or BMP, the file named after the image's whole name plus `.screen-mark-signature.json`.
2. Check `format` and `algorithm`, decode `public_key` and `signature`, and verify the Ed25519 signature over the UTF-8 bytes of the `manifest` string.
3. Read the manifest, decode the image to 8-bit RGBA, and compare its size and the SHA-256 of its pixels with `image`.
4. Compare the key's fingerprint with the one the sender gave you.

This script does all four with Python 3, Pillow and the `openssl` command (3.0 or newer), and agrees with `screen-mark verify` on PNG, WebP and BMP files:

```python
# python check_signature.py shot.png
import base64, hashlib, json, os, struct, subprocess, sys, tempfile, zlib
from PIL import Image

def png_signatures(data):
    """The text of every iTXt chunk named screen-mark-signature."""
    found, at = [], 8
    while at + 12 <= len(data):
        length, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + length]
        if kind == b"iTXt":
            keyword, _, rest = body.partition(b"\0")
            if keyword == b"screen-mark-signature":
                compressed = rest[0]
                _, _, rest = rest[2:].partition(b"\0")  # language tag
                _, _, text = rest.partition(b"\0")      # translated keyword
                found.append(zlib.decompress(text) if compressed else text)
        if kind == b"IEND":
            break
        at += 12 + length
    return found

path = sys.argv[1]
data = open(path, "rb").read()
if data.startswith(b"\x89PNG\r\n\x1a\n"):
    found = png_signatures(data)
    if len(found) != 1:
        sys.exit("unsigned" if not found else "invalid: more than one signature")
    envelope = json.loads(found[0].decode("utf-8"))
else:  # WebP or BMP: the file beside it
    sidecar = path + ".screen-mark-signature.json"
    if not os.path.exists(sidecar):
        sys.exit("unsigned")
    envelope = json.load(open(sidecar, encoding="utf-8"))

assert envelope["format"] == "screen-mark-signature/1"
assert envelope["algorithm"] == "ed25519"
manifest_bytes = envelope["manifest"].encode("utf-8")
public_key = base64.b64decode(envelope["public_key"])
print("key fingerprint", hashlib.sha256(public_key).hexdigest())

# 1. The signature is over the manifest's bytes, exactly as stored.
with tempfile.TemporaryDirectory() as tmp:
    files = {
        # The raw key as a SubjectPublicKeyInfo (RFC 8410).
        "key.der": bytes.fromhex("302a300506032b6570032100") + public_key,
        "manifest": manifest_bytes,
        "signature": base64.b64decode(envelope["signature"]),
    }
    for name, content in files.items():
        with open(os.path.join(tmp, name), "wb") as f:
            f.write(content)
    checked = subprocess.run(
        ["openssl", "pkeyutl", "-verify", "-pubin", "-keyform", "DER",
         "-inkey", os.path.join(tmp, "key.der"), "-rawin",
         "-in", os.path.join(tmp, "manifest"),
         "-sigfile", os.path.join(tmp, "signature")],
        capture_output=True)
if checked.returncode != 0:
    sys.exit("invalid: the manifest is not what this key signed")

# 2. The pixels are the ones the manifest names.
manifest = json.loads(manifest_bytes)
assert manifest["format"] == "screen-mark-manifest/1"
image = Image.open(path).convert("RGBA")
if image.size != (manifest["image"]["width"], manifest["image"]["height"]):
    sys.exit("invalid: the image is not the size that was signed")
if hashlib.sha256(image.tobytes()).hexdigest() != manifest["image"]["sha256"]:
    sys.exit("invalid: the pixels have changed since it was signed")
print("valid, signed", manifest["time"], "by Screen Mark", manifest["app_version"])
```

Any Ed25519 library does instead of `openssl`: PyNaCl's `VerifyKey(public_key).verify(manifest_bytes, signature)`, Go's `ed25519.Verify`, or Node's `crypto.verify(null, ...)`.
