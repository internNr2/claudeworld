# /// script
# requires-python = ">=3.11"
# dependencies = ["numpy>=2", "pillow>=11", "scipy>=1.14"]
# ///
"""Fetches real elevation and buildings of a region into a data pack.

    uv run scripts/fetch_region.py --lat 42.422 --lon 11.115 --size-km 4.0 --out packs/tuscany_2100

Writes heightmap.png, terrain_dem.ron and structures.ron; other files of the pack are left alone.
World axes: x runs east, z runs south, the origin is the north-west corner of the region.
"""

import argparse
import io
import json
import math
import re
import urllib.parse
import urllib.request
from pathlib import Path

import numpy as np
from PIL import Image
from scipy import ndimage

TILES = "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png"
OVERPASS = "https://overpass-api.de/api/interpreter"
ZOOM = 13
PIXEL_M = 10.0  # of the heightmap
SEA_BELOW_M = 0.5
SEA_PIXELS = 50  # smallest patch that is sea and not a flat spot
SEA_SLOPE = 0.08
SEA_DEPTH_M = 32.0
SPACING_M = 22.0  # between building centres
GAP_M = 2.5  # between footprints (the engine asks for 2)
SIDE_M = (4.0, 40.0)  # footprints that become ruins
SHORE_M = 1.5  # lowest ground that is built on
LANDMARKS = {"church", "chapel", "cathedral", "castle", "tower", "monastery", "villa", "ruins"}
TOWERS = {"church", "cathedral", "tower", "castle"}
SHEDS = {"shed", "garage", "garages", "hut", "roof", "farm_auxiliary", "greenhouse", "ruins"}


def get(url, data=None):
    request = urllib.request.Request(url, data, {"User-Agent": "region-fetcher/1.0"})
    with urllib.request.urlopen(request, timeout=180) as response:
        return response.read()


def tile_xy(lat, lon):
    """Continuous Web Mercator tile coordinates."""
    n = 2**ZOOM
    return (lon + 180) / 360 * n, (1 - np.arcsinh(np.tan(np.radians(lat))) / math.pi) / 2 * n


def sample(grid, x, y):
    """Bilinear samples of `grid`, where whole numbers are pixel centres."""
    return ndimage.map_coordinates(grid, [y, x], order=1, mode="nearest")


def with_sea_bed(elevation):
    """The tiles show the sea as a plate at 0 m: gives it a made-up bed that falls from the shore."""
    label, count = ndimage.label(elevation < SEA_BELOW_M)
    sizes = ndimage.sum_labels(np.ones_like(elevation), label, np.arange(count + 1))
    sea = (label > 0) & (sizes[label] >= SEA_PIXELS)
    shore_m = ndimage.distance_transform_edt(sea) * PIXEL_M
    bed = -np.minimum(0.5 + SEA_SLOPE * shore_m, SEA_DEPTH_M)
    return np.where(sea, bed, np.maximum(elevation, SEA_BELOW_M))


def fetch_elevation(to_latlon, size_m):
    """Elevation in metres at the pixel centres of the heightmap."""
    n = round(size_m / PIXEL_M)
    centres = (np.arange(n) + 0.5) * size_m / n
    lat, lon = to_latlon(*np.meshgrid(centres, centres))
    tx, ty = tile_xy(lat, lon)
    x0, x1, y0, y1 = int(tx.min()), int(tx.max()), int(ty.min()), int(ty.max())
    rows = []
    for y in range(y0, y1 + 1):
        tiles = [get(TILES.format(z=ZOOM, x=x, y=y)) for x in range(x0, x1 + 1)]
        rows.append(np.hstack([np.asarray(Image.open(io.BytesIO(t)).convert("RGB")) for t in tiles]))
    r, g, b = np.moveaxis(np.vstack(rows).astype(float), -1, 0)
    return with_sea_bed(sample(r * 256 + g + b / 256 - 32768, (tx - x0) * 256 - 0.5, (ty - y0) * 256 - 0.5))


def number(text):
    match = re.match(r"\s*([\d.]+)", text or "")
    return float(match[1]) if match else None


def ruin(tags, area_m2):
    """Architecture, height, walls and decay of the ruin that is left of a building."""
    kind = tags.get("building", "yes")
    if tags.get("amenity") == "place_of_worship" and kind == "yes":
        kind = "church"
    levels = number(tags.get("building:levels")) or (2 if area_m2 > 90 else 1)
    height_m = number(tags.get("height")) or 3.2 * levels
    if kind in TOWERS:
        return "Watchtower", min(max(height_m, 9.0), 20.0), "limestone", 0.3
    if kind in SHEDS or area_m2 < 35:
        return "Foundation", 1.6, "limestone", 0.6
    return "BunkerShell", min(max(height_m, 3.0), 12.0), "sandstone", 0.3


def fetch_buildings(bounds, to_xz, elevation, size_m, limit):
    """The most notable buildings that keep their distance, as pinned structures."""
    query = f'[out:json][timeout:120];way["building"]({",".join(f"{b:.6f}" for b in bounds)});out center bb;'
    ways = json.loads(get(OVERPASS, urllib.parse.urlencode({"data": query}).encode()))["elements"]
    found = []
    for way in ways:
        box, tags = way["bounds"], way.get("tags", {})
        x0, z0 = to_xz(box["maxlat"], box["minlon"])
        x1, z1 = to_xz(box["minlat"], box["maxlon"])
        w, d = x1 - x0, z1 - z0
        if not (SIDE_M[0] <= min(w, d) and max(w, d) <= SIDE_M[1]):
            continue
        if min(x0, z0) < SPACING_M or max(x1, z1) > size_m - SPACING_M:
            continue
        xs, zs = np.meshgrid(np.linspace(x0, x1, 3), np.linspace(z0, z1, 3))
        if sample(elevation, xs / PIXEL_M - 0.5, zs / PIXEL_M - 0.5).min() < SHORE_M:
            continue
        landmark = tags.get("building") in LANDMARKS or "historic" in tags or "amenity" in tags
        found.append((not landmark, -w * d, way["id"], (x0 + x1) / 2, (z0 + z1) / 2, w, d, tags))
    kept = []
    for b in sorted(found, key=lambda b: b[:3]):
        _, _, _, x, z, w, d, _ = b
        clear = all(
            math.hypot(x - k[3], z - k[4]) >= SPACING_M
            and max(abs(x - k[3]) - (w + k[5]) / 2, abs(z - k[4]) - (d + k[6]) / 2) >= GAP_M
            for k in kept
        )
        if clear:
            kept.append(b)
        if len(kept) == limit:
            break
    print(f"{len(ways)} buildings in OpenStreetMap, {len(found)} usable, {len(kept)} kept")
    return kept


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--lat", type=float, required=True, help="centre, degrees north")
    parser.add_argument("--lon", type=float, required=True, help="centre, degrees east")
    parser.add_argument("--size-km", type=float, default=4.0)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--max-buildings", type=int, default=220)
    args = parser.parse_args()

    size_m = args.size_km * 1000
    lat_m = 111_132.95 - 559.85 * math.cos(math.radians(2 * args.lat))  # per degree, WGS84
    lon_m = 111_412.84 * math.cos(math.radians(args.lat)) - 93.5 * math.cos(math.radians(3 * args.lat))
    to_latlon = lambda x, z: (args.lat - (z - size_m / 2) / lat_m, args.lon + (x - size_m / 2) / lon_m)
    to_xz = lambda lat, lon: (size_m / 2 + (lon - args.lon) * lon_m, size_m / 2 - (lat - args.lat) * lat_m)
    args.out.mkdir(parents=True, exist_ok=True)

    elevation = fetch_elevation(to_latlon, size_m)
    lo, hi = math.floor(elevation.min()), math.ceil(elevation.max())
    grey = np.round((elevation - lo) / (hi - lo) * 65535).astype(np.uint16)
    Image.fromarray(grey).save(args.out / "heightmap.png", optimize=True)
    source = f"// Written by scripts/fetch_region.py: {args.size_km:g} km around {args.lat} N, {args.lon} E.\n"
    (args.out / "terrain_dem.ron").write_text(
        f"""{source}// Elevation: AWS Terrain Tiles (Mapzen / Tilezen and their sources, see
// https://github.com/tilezen/joerd/blob/master/docs/attribution.md);
// the sea bed is made up. Format: `cw_data::dem`.
(
    image: "heightmap.png",
    size_m: ({size_m:.1f}, {size_m:.1f}),
    min_m: {lo:.1f},
    max_m: {hi:.1f},
    sea_level_m: 80.0,
    erosion_passes: 0,
    detail_amplitude_m: 1.2,
)
"""
    )
    print(f"elevation {elevation.min():.1f} to {elevation.max():.1f} m, {elevation.shape[0]} px")

    (south, west), (north, east) = to_latlon(0, size_m), to_latlon(size_m, 0)
    lines = []
    for *_, way, x, z, w, d, tags in fetch_buildings((south, west, north, east), to_xz, elevation, size_m, args.max_buildings):
        kind, height_m, wall, decay = ruin(tags, w * d)
        lines.append(
            f"        (x_m: {x:.1f}, z_m: {z:.1f}, width_m: {w:.1f}, depth_m: {d:.1f}, height_m: {height_m:.1f}, "
            f'kind: {kind}, wall_material: "{wall}", floor_material: "sandstone", decay: {decay}), // way {way}\n'
        )
    (args.out / "structures.ron").write_text(
        f"""{source}// Building footprints (c) OpenStreetMap contributors, Open Database License (ODbL) 1.0,
// https://www.openstreetmap.org/copyright. Heights are guesses where the map has none, walls and
// decay are invented. Format: `cw_data::structures`.
(
    enabled: true,
    rules: [],
    pinned: [
{"".join(lines)}    ],
)
"""
    )


if __name__ == "__main__":
    main()
