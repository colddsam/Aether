# RESEARCH_PAPERS.md — SOTA Algorithms & Technical Foundations

Implement these modern techniques progressively according to `ROADMAP.md`:

## 1. Rendering & Geometry
- **Virtualized Geometry (Nanite-style Meshlets):** Partition high-poly meshes into 64–128 triangle clusters (meshlets) organized in a hierarchical DAG. Perform two-pass GPU-driven frustum + Hi-Z occlusion culling and render into a **Visibility Buffer** to decouple geometry complexity from shading.
- **Global Illumination (Lumen-style + ReSTIR):**
  - *Real-time scalable GI:* Surface cache + Signed Distance Field (SDF) tracing + Screen-Space GI fallback.
  - *High-end GI:* **Gradient-Domain ReSTIR Path Tracing** (Eurographics 2026) for low-noise, multi-bounce dynamic lighting.
- **Hybrid Neural / Gaussian Rendering:** Support **3D Gaussian Splatting (3DGS)** and material-aware mesh reconstruction (**GS-2M**, Eurographics 2026) so scanned or AI-generated assets render seamlessly alongside traditional meshes.
- **Volumetrics:** Froxel-based real-time volumetric fog, clouds, and smoke inspired by **SMOLDER** (SIGGRAPH 2026).

## 2. Built-in 3D Asset Studio (`aether_dcc`)
- **Topology Kernel:** Implement a **Half-Edge / BMesh** data structure supporting non-manifold edits: Extrude, Bevel, Loop Cut, Inset, Boolean CSG, and Catmull-Clark Subdivision.
- **Sculpting & Retopology:** Dynamic BVH-accelerated brush engine (Grab, Clay, Crease, Smooth) + Voxel Remesher.
- **UV & Materials:** LSCM / ABF++ automatic UV unwrapping + tight atlas packing (**TABI**, Eurographics 2026) + Node-based procedural PBR material graph compiling directly to WGSL.

## 3. Physics & Collision
- **Solver:** Extended Position Based Dynamics (XPBD) for unified rigid bodies, cloth, and soft bodies.
- **Collision Meshes:** Automated **Convex Primitive Decomposition** (Eurographics 2026) for fast, accurate collision hulls on user-modeled assets.