# SPDX-License-Identifier: GPL-3.0-or-later
"""Image files for textures."""

import os
import struct
import zlib

import bpy
import numpy as np

LARGEST = 8192


def _is_usable(data):
    return data[:8] == b"\x89PNG\r\n\x1a\n" or data[:3] == b"\xff\xd8\xff"


def png(pixels):
    """Rows of 8-bit colours, the top one first, with 3 or 4 channels."""
    height, width, channels = pixels.shape
    rows = np.zeros((height, 1 + width * channels), np.uint8)
    rows[:, 1:] = pixels.reshape(height, -1)

    def chunk(kind, data):
        end = struct.pack(">I", zlib.crc32(kind + data))
        return struct.pack(">I", len(data)) + kind + data + end

    head = struct.pack(">IIBBBBB", width, height, 8, {3: 2, 4: 6}[channels], 0, 0, 0)
    body = chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(rows.tobytes(), 6))
    return b"\x89PNG\r\n\x1a\n" + body + chunk(b"IEND", b"")


def pixels_of(image):
    """The colours of an image as in an 8-bit file, the top row first."""
    width, height = image.size
    values = np.empty(width * height * image.channels, np.float32)
    image.pixels.foreach_get(values)
    values = values.reshape(height, width, image.channels)[::-1]
    if image.channels < 3:
        values = np.repeat(values[:, :, :1], 3, axis=2)
    if image.is_float and image.colorspace_settings.name != "Non-Color":
        # Such images hold light, and files hold sRGB.
        light = np.clip(values[:, :, :3], 0, 1)
        curve = np.where(light <= 0.0031308, light * 12.92, 1.055 * light ** (1 / 2.4) - 0.055)
        values = np.concatenate((curve, values[:, :, 3:]), axis=2)
    return (np.clip(np.nan_to_num(values), 0, 1) * 255 + 0.5).astype(np.uint8)


def file_of(image):
    """The content of a PNG or JPEG file with this image. Raises ValueError with the reason."""
    if image.source not in {"FILE", "GENERATED"}:
        raise ValueError("only single images are shared, not tiles, sequences or films")
    if not image.is_dirty:
        if image.packed_file:
            data = bytes(image.packed_file.data)
            if _is_usable(data):
                return data
        elif image.source == "FILE":
            path = bpy.path.abspath(image.filepath_raw, library=image.library)
            if os.path.isfile(path) and os.path.getsize(path) < 1 << 28:
                with open(path, "rb") as file:
                    data = file.read()
                if _is_usable(data):
                    return data
    width, height = image.size
    if not width or not height:
        raise ValueError("the image file is missing")
    if max(width, height) > LARGEST:
        raise ValueError(f"it is larger than {LARGEST} pixels")
    return png(pixels_of(image))


def load(name, data, is_colour):
    """A packed image from the content of a file."""
    image = bpy.data.images.new(name, 1, 1)
    image.pack(data=data, data_len=len(data))
    image.source = "FILE"
    image.colorspace_settings.name = "sRGB" if is_colour else "Non-Color"
    return image
