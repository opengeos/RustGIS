---
name: raster-analysis
description: Work with raster layers (gridded cells, not features) — spectral indices, change between two rasters, slope, hillshade and band math, and a summary of a raster per polygon. Use for "water index", "burn scar", "change between dates", "mean of a raster per district".
---

# Raster analysis

1. **Get the raster.** `list_layers` shows what's loaded; a file or web raster comes in through the `add-data`
   skill. For satellite scenes, `stac.search` with `"bbox": "view"`, a `"datetime"` range and `"maxCloud"`
   lists items (it reads the network, so the user is asked first). By default it also adds the items'
   footprints and zooms to them, so give `"footprints": false` to keep the view the index will read. One
   scene's index then comes straight from `stac.addIndex`, which reads only the box asked for and applies the
   scene's own scale and offset, from an item of the search:
   `{"item": I, "index": "ndwi", "bbox": "view"}`. Tiles of one grid join with `raster.mosaic`.
2. **Compute.** Every command below adds a new raster layer; give it a clear `"name"`.
   - Index of a loaded multiband raster: `raster.index` `{"layer": R, "index": "ndwi", "green": 2, "nir": 4}`.
     The band numbers are the layer's own, so find which band is which first and ask if it isn't clear. Needs:
     `ndvi` and `savi` nir and red; `ndwi` green and nir; `nbr` nir and swir; `ndbi` swir and nir; `evi` nir, red
     and blue; `ci` nir and green; `gemi` nir and red. `savi`, `evi` and `gemi` expect reflectance from 0 to 1:
     a loaded raster stored as whole numbers (0 to 10000, say) is not scaled for you, so confirm its scale with
     the user and apply it first.
   - Change between two dates: `raster.change` `{"before": A, "after": B, "method": "difference"}` (or `"ratio"`,
     `"percent"`). It resamples the second raster onto the first's grid itself, so the result is on the first's
     grid. Use `raster.project` only when the user wants to choose the grid or the resampling.
   - Terrain and band math: `raster.function` `{"layer": R, "function": "slope", "units": "degrees"}`;
     `"hillshade"`, `"aspect"` and `"remap"` are the other everyday ones, and `"bandMath"` takes an `"expression"`
     such as `(b4-b3)/(b4+b3)`.
   - A grid of your choosing: `raster.project` `{"layer": R, "crs": 32633, "cellSize": 30, "resampling": "average"}`.
     Slope and hillshade read a cell at its stored size, so for them use a projected grid in metres, not
     degrees or Web Mercator.
3. **Summarize by zone.** `run_tool` `zonalStats` with `{"raster": R, "polygons": P, "stats": "Mean,Min,Max"}`
   gives a copy of the polygon layer with the statistics as fields. `describe_tool` lists the rest. Style the
   result with the `thematic-map` skill.
4. **Check and report.** Read each command's reply, and report whatever notices it gives: cells left without a
   value (`raster.index` counts them for some indices), a band or grid it refused. Say which layers you made,
   their coordinate system and the value range, and which index, method or statistic you used and why. Each
   step can be undone.
