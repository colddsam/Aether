using System;
using System.Collections.Generic;
using System.Linq;

namespace Aether.Core
{
    public static class ShapeChecks
    {
        /// <summary>So that nothing below reads past the end of a list.</summary>
        public static void Check(this Shape s)
        {
            long corners = s.FaceSizes.Sum(n => (long)n), count = s.Positions.Length / 3;
            bool Fits(long length, long wanted) => length == 0 || length == wanted;
            var fits = s.Positions.Length % 3 == 0 && corners == s.FaceVerts.Length
                && Fits(s.Uvs.Length, 2 * corners) && Fits(s.Colors.Length, 4 * corners)
                && (s.MoreUvs.Length == 0 || corners > 0 && s.MoreUvs.Length % (2 * corners) == 0
                    && s.MoreUvs.Length <= 6 * corners) && (s.PerVertex == 4 || s.PerVertex == 8)
                && Fits(s.FaceFlags.Length, s.FaceSizes.Length)
                && Fits(s.Slots.Length, s.FaceSizes.Length) && s.Edges.Length % 2 == 0
                && Fits(s.EdgeFlags.Length, s.Edges.Length / 2) && Fits(s.Bones.Length, s.PerVertex * count)
                && s.Bones.Length == s.Weights.Length && s.FaceVerts.All(v => v < count)
                && s.Edges.All(v => v < count) && s.Bones.All(b => b < s.Joints.Count)
                && s.Slots.All(n => n < 4096) && (s.ToRig == null || s.ToRig.Length == 12)
                && s.Shapes.All(k => k.Shifts.Length == 3 * k.Verts.Length && k.Verts.All(v => v < count));
            if (!fits) throw new AetherException("A mesh in the package is damaged.");
        }
    }

    /// <summary>A mesh of triangles, as graphics cards want it.</summary>
    public class TriangleMesh
    {
        public float[] Positions = { }, Normals = { }, Uvs = { };
        /// <summary>Triangles of each material slot.</summary>
        public List<int[]> Slots = new List<int[]>();
        /// <summary>Up to three further sets of UVs, one whole set after the other.</summary>
        public float[] MoreUvs = { };
        /// <summary>Linear red, green, blue and alpha of each vertex.</summary>
        public float[] Colors = { };
        /// <summary>`PerVertex` for each vertex, with weights that add up to 1, or empty.</summary>
        public int[] Bones = { };
        public int PerVertex = 4;
        public float[] Weights = { };
        /// <summary>Names, strengths and how far each moves every vertex.</summary>
        public List<(string Name, float Strength, float[] Shifts)> Shapes =
            new List<(string Name, float Strength, float[] Shifts)>();
    }

    /// <summary>Turns polygons into triangles and back. Both are in Unity's axes.</summary>
    public static class Geometry
    {
        const uint Sharp = 4, Smooth = 8;

        struct V
        {
            public double X, Y, Z;
            public V(double x, double y, double z) => (X, Y, Z) = (x, y, z);
            public static V operator -(V a, V b) => new V(a.X - b.X, a.Y - b.Y, a.Z - b.Z);
            public static V operator +(V a, V b) => new V(a.X + b.X, a.Y + b.Y, a.Z + b.Z);
            public static V operator *(V a, double f) => new V(a.X * f, a.Y * f, a.Z * f);
            public double Dot(V b) => X * b.X + Y * b.Y + Z * b.Z;
            public V Cross(V b) => new V(Y * b.Z - Z * b.Y, Z * b.X - X * b.Z, X * b.Y - Y * b.X);
            public double Length => Math.Sqrt(Dot(this));
            public V Unit => Length > 1e-30 ? this * (1 / Length) : new V(0, 0, 0);
        }

        static V At(float[] list, long i) => new V(list[3 * i], list[3 * i + 1], list[3 * i + 2]);

        static ulong Edge(uint a, uint b) => a < b ? (ulong)a << 32 | b : (ulong)b << 32 | a;

        public static TriangleMesh ToTriangles(Shape s)
        {
            int faces = s.FaceSizes.Length, corners = s.FaceVerts.Length;
            var start = new int[faces + 1];
            for (var f = 0; f < faces; f++) start[f + 1] = start[f] + (int)s.FaceSizes[f];
            var normals = new V[faces];
            var faceOf = new int[corners];
            for (var f = 0; f < faces; f++)
            {
                // The sum over all corners also works for faces that are bent or hollow.
                var sum = new V(0, 0, 0);
                var first = corners == 0 || start[f] == start[f + 1] ? default : At(s.Positions, s.FaceVerts[start[f]]);
                for (var c = start[f]; c < start[f + 1]; c++)
                {
                    faceOf[c] = f;
                    var next = c + 1 < start[f + 1] ? c + 1 : start[f];
                    sum += (At(s.Positions, s.FaceVerts[c]) - first).Cross(At(s.Positions, s.FaceVerts[next]) - first);
                }
                normals[f] = sum.Unit;
            }

            // Corners at a point share a normal as long as only smooth edges are between them.
            var group = Enumerable.Range(0, corners).ToArray();
            int Root(int c)
            {
                while (group[c] != c) c = group[c] = group[group[c]];
                return c;
            }
            int Next(int c) => c + 1 < start[faceOf[c] + 1] ? c + 1 : start[faceOf[c]];
            var hard = new HashSet<ulong>();
            for (var e = 0; e < s.EdgeFlags.Length; e++)
                if ((s.EdgeFlags[e] & Sharp) != 0) hard.Add(Edge(s.Edges[2 * e], s.Edges[2 * e + 1]));
            // Corner that an edge begins at, or -1 if more than two faces meet there.
            var sides = new Dictionary<ulong, List<int>>();
            for (var c = 0; c < corners; c++)
            {
                if (s.FaceFlags.Length == 0 || (s.FaceFlags[faceOf[c]] & Smooth) == 0) continue;
                var edge = Edge(s.FaceVerts[c], s.FaceVerts[Next(c)]);
                if (hard.Contains(edge)) continue;
                if (!sides.TryGetValue(edge, out var list)) sides[edge] = list = new List<int>(2);
                list.Add(c);
            }
            foreach (var list in sides.Values.Where(l => l.Count == 2))
            {
                int a = list[0], b = list[1];
                foreach (var x in new[] { a, Next(a) })
                    foreach (var y in new[] { b, Next(b) })
                        if (s.FaceVerts[x] == s.FaceVerts[y]) group[Root(x)] = Root(y);
            }
            var sums = new V[corners];
            for (var c = 0; c < corners; c++)
            {
                var f = faceOf[c];
                var before = c > start[f] ? c - 1 : start[f + 1] - 1;
                var here = At(s.Positions, s.FaceVerts[c]);
                var turn = (At(s.Positions, s.FaceVerts[Next(c)]) - here).Unit
                    .Dot((At(s.Positions, s.FaceVerts[before]) - here).Unit);
                sums[Root(c)] += normals[f] * Math.Acos(Math.Max(-1, Math.Min(1, turn)));
            }

            // Further UVs and colours as one number, which is the same where they are.
            var extra = new int[corners];
            var extras = new Dictionary<(int, float, float), int>();
            void Tell(float[] list, int first, int width)
            {
                for (var c = 0; c < corners; c++)
                {
                    var key = (extra[c], list[first + width * c], list[first + width * c + 1]);
                    if (!extras.TryGetValue(key, out var number)) extras[key] = number = extras.Count + 1;
                    extra[c] = number;
                }
            }
            for (var set = 0; set < s.MoreUvs.Length; set += 2 * corners) Tell(s.MoreUvs, set, 2);
            for (var i = 0; i < s.Colors.Length && i < 4; i += 2) Tell(s.Colors, i, 4);

            // One vertex for each point, normal, place in the texture and colour.
            var known = new Dictionary<(uint, int, int, float, float), int>();
            List<float> positions = new List<float>(), directions = new List<float>(), uvs = new List<float>();
            var origin = new List<uint>();
            var source = new List<int>();
            var vertex = new int[corners];
            for (var c = 0; c < corners; c++)
            {
                var (point, root) = (s.FaceVerts[c], Root(c));
                var (u, v) = s.Uvs.Length > 0 ? (s.Uvs[2 * c], s.Uvs[2 * c + 1]) : (0f, 0f);
                if (!known.TryGetValue((point, root, extra[c], u, v), out vertex[c]))
                {
                    known[(point, root, extra[c], u, v)] = vertex[c] = origin.Count;
                    origin.Add(point);
                    source.Add(c);
                    for (var i = 0; i < 3; i++) positions.Add(s.Positions[3 * point + i]);
                    var n = sums[root].Unit;
                    if (n.Length < 0.5) n = normals[faceOf[c]];
                    directions.AddRange(new[] { (float)n.X, (float)n.Y, (float)n.Z });
                    uvs.AddRange(new[] { u, v });
                }
            }
            var slots = s.Slots.Length > 0 ? (int)s.Slots.Max() + 1 : 1;
            var triangles = Enumerable.Range(0, slots).Select(_ => new List<int>()).ToList();
            for (var f = 0; f < faces; f++)
                foreach (var c in Cut(s, start[f], start[f + 1], normals[f]))
                    triangles[s.Slots.Length > 0 ? (int)s.Slots[f] : 0].Add(vertex[c]);

            var out_ = new TriangleMesh
            {
                Positions = positions.ToArray(), Normals = directions.ToArray(),
                Uvs = s.Uvs.Length > 0 ? uvs.ToArray() : new float[0],
                Slots = triangles.Select(t => t.ToArray()).ToList(), PerVertex = s.PerVertex,
                Colors = s.Colors.Length == 0 ? new float[0]
                    : source.SelectMany(c => Enumerable.Range(4 * c, 4).Select(i => s.Colors[i])).ToArray(),
                MoreUvs = Enumerable.Range(0, corners > 0 ? s.MoreUvs.Length / (2 * corners) : 0).SelectMany(set => source
                    .SelectMany(c => new[] { s.MoreUvs[2 * (corners * set + c)], s.MoreUvs[2 * (corners * set + c) + 1] })).ToArray(),
            };
            if (s.HasTies && s.Joints.Count > 0)
            {
                var width = s.PerVertex;
                (out_.Bones, out_.Weights) = (new int[width * origin.Count], new float[width * origin.Count]);
                for (var i = 0; i < out_.Bones.Length; i++)
                {
                    var from = width * origin[i / width] + i % width;
                    // Without a list, all follow the first bone.
                    out_.Bones[i] = s.Bones.Length > 0 ? (int)s.Bones[from] : 0;
                    out_.Weights[i] = s.Bones.Length > 0 ? s.Weights[from] / 65535f : i % width == 0 ? 1 : 0;
                }
            }
            foreach (var key in s.Shapes)
            {
                var place = new Dictionary<uint, int>();
                for (var i = 0; i < key.Verts.Length; i++) place[key.Verts[i]] = i;
                var shifts = new float[3 * origin.Count];
                for (var i = 0; i < origin.Count; i++)
                    if (place.TryGetValue(origin[i], out var at)) Array.Copy(key.Shifts, 3 * at, shifts, 3 * i, 3);
                out_.Shapes.Add((key.Name, key.Rest, shifts));
            }
            return out_;
        }

        /// <summary>Cuts a face into triangles, by cutting off corners that stick out.</summary>
        static IEnumerable<int> Cut(Shape s, int from, int to, V normal)
        {
            var left = Enumerable.Range(from, to - from).ToList();
            V P(int c) => At(s.Positions, s.FaceVerts[c]);
            while (left.Count > 3)
            {
                var (best, most) = (0, double.NegativeInfinity);
                for (var i = 0; i < left.Count; i++)
                {
                    int a = left[(i + left.Count - 1) % left.Count], b = left[i], c = left[(i + 1) % left.Count];
                    V A = P(a), B = P(b), C = P(c);
                    var area = (B - A).Cross(C - A).Dot(normal);
                    if (area <= 0) continue;
                    bool Inside(V p) => (B - A).Cross(p - A).Dot(normal) >= 0
                        && (C - B).Cross(p - B).Dot(normal) >= 0 && (A - C).Cross(p - C).Dot(normal) >= 0;
                    bool IsSame(int q) => s.FaceVerts[q] == s.FaceVerts[a] || s.FaceVerts[q] == s.FaceVerts[b]
                        || s.FaceVerts[q] == s.FaceVerts[c];
                    if (left.Any(q => !IsSame(q) && Inside(P(q)))) continue;
                    // Round triangles look better than slivers.
                    var around = (B - A).Dot(B - A) + (C - B).Dot(C - B) + (A - C).Dot(A - C);
                    if (area / around > most) (best, most) = (i, area / around);
                }
                yield return left[(best + left.Count - 1) % left.Count];
                yield return left[best];
                yield return left[(best + 1) % left.Count];
                left.RemoveAt(best);
            }
            if (left.Count == 3)
                foreach (var c in left) yield return c;
        }

        /// <summary>Joins vertices that only differ in their normal or place in the texture, which
        /// edges and corners say instead.</summary>
        public static Shape ToPolygons(TriangleMesh m)
        {
            int count = m.Positions.Length / 3, width = m.PerVertex;
            bool hasColors = m.Colors.Length == 4 * count, hasMore = count > 0 && m.MoreUvs.Length % (2 * count) == 0;
            bool hasNormals = m.Normals.Length == 3 * count && count > 0, hasUvs = m.Uvs.Length == 2 * count;
            var point = new int[count];
            var origin = new List<int>();
            var known = new Dictionary<(float, float, float), List<int>>();
            bool IsSame(float[] list, int each, int a, int b)
            {
                for (var i = 0; i < each; i++)
                    if (list[each * a + i] != list[each * b + i]) return false;
                return true;
            }
            bool MovesAlike(int a, int b)
            {
                if (m.Bones.Length > 0 && !IsSame(m.Weights, width, a, b)) return false;
                for (var i = 0; i < width && m.Bones.Length > 0; i++)
                    if (m.Weights[width * a + i] > 0 && m.Bones[width * a + i] != m.Bones[width * b + i]) return false;
                return m.Shapes.All(k => IsSame(k.Shifts, 3, a, b));
            }
            int Point(int v)
            {
                if (point[v] > 0) return point[v] - 1;
                // Adding 0 makes -0 the same as 0.
                var key = (m.Positions[3 * v] + 0f, m.Positions[3 * v + 1] + 0f, m.Positions[3 * v + 2] + 0f);
                if (!known.TryGetValue(key, out var here)) known[key] = here = new List<int>(1);
                var found = here.FindIndex(p => MovesAlike(origin[p], v));
                if (found < 0)
                {
                    here.Add(origin.Count);
                    origin.Add(v);
                    found = here.Count - 1;
                }
                point[v] = here[found] + 1;
                return here[found];
            }

            List<uint> sizes = new List<uint>(), verts = new List<uint>(), slots = new List<uint>();
            var uvs = new List<float>();
            // The vertex that each corner came from.
            var source = new List<int>();
            // The normals at both ends of each edge, and whether all its faces agree.
            var edges = new Dictionary<ulong, (V A, V B, bool IsSharp)>();
            var seen = new HashSet<(int, int, int)>();
            for (var slot = 0; slot < m.Slots.Count; slot++)
            {
                var list = m.Slots[slot];
                for (var t = 0; t + 2 < list.Length; t += 3)
                {
                    int a = Point(list[t]), b = Point(list[t + 1]), c = Point(list[t + 2]);
                    if (a == b || b == c || c == a) continue;
                    // The same triangle twice would only flicker.
                    var turned = a < b && a < c ? (a, b, c) : b < c ? (b, c, a) : (c, a, b);
                    if (!seen.Add(turned)) continue;
                    sizes.Add(3);
                    slots.Add((uint)slot);
                    for (var i = 0; i < 3; i++)
                    {
                        int v = list[t + i], w = list[t + (i + 1) % 3];
                        uint p = (uint)point[v] - 1, q = (uint)point[w] - 1;
                        verts.Add(p);
                        source.Add(v);
                        if (hasUvs) uvs.AddRange(new[] { m.Uvs[2 * v], m.Uvs[2 * v + 1] });
                        if (!hasNormals) continue;
                        var (first, second) = p < q ? (At(m.Normals, v), At(m.Normals, w)) : (At(m.Normals, w), At(m.Normals, v));
                        var edge = Edge(p, q);
                        if (!edges.TryGetValue(edge, out var old)) edges[edge] = (first, second, false);
                        else if ((old.A - first).Length > 0.01 || (old.B - second).Length > 0.01)
                            edges[edge] = (old.A, old.B, true);
                    }
                }
            }
            var hard = edges.Where(e => e.Value.IsSharp).Select(e => e.Key).OrderBy(e => e).ToList();
            var out_ = new Shape
            {
                Positions = origin.SelectMany(v => Enumerable.Range(3 * v, 3).Select(i => m.Positions[i] + 0f)).ToArray(),
                FaceSizes = sizes.ToArray(), FaceVerts = verts.ToArray(),
                Uvs = uvs.Any(x => x != 0) ? uvs.ToArray() : new float[0],
                Slots = slots.Any(x => x != 0) ? slots.ToArray() : new uint[0],
                FaceFlags = hasNormals ? sizes.Select(_ => Smooth).ToArray() : new uint[0],
                Edges = hard.SelectMany(e => new[] { (uint)(e >> 32), (uint)e }).ToArray(),
                EdgeFlags = hard.Select(_ => Sharp).ToArray(),
                HasTies = m.Bones.Length > 0 || m.Shapes.Count > 0, PerVertex = width,
                MoreUvs = !hasMore ? new float[0] : Enumerable.Range(0, m.MoreUvs.Length / (2 * count)).SelectMany(set => source
                    .SelectMany(v => new[] { m.MoreUvs[2 * (count * set + v)], m.MoreUvs[2 * (count * set + v) + 1] })).ToArray(),
                Colors = !hasColors || m.Colors.All(x => x == 1) ? new float[0]
                    : source.SelectMany(v => Enumerable.Range(4 * v, 4).Select(i => m.Colors[i])).ToArray(),
            };
            if (m.Bones.Length > 0)
            {
                (out_.Bones, out_.Weights) = (new uint[width * origin.Count], new uint[width * origin.Count]);
                for (var p = 0; p < origin.Count; p++) Share(m, origin[p], out_, p);
            }
            foreach (var (name, rest, shifts) in m.Shapes)
            {
                var key = new ShapeKey { Name = name, Rest = rest };
                var moved = Enumerable.Range(0, origin.Count).Where(p => At(shifts, origin[p]).Length > 1e-7).ToArray();
                key.Verts = moved.Select(p => (uint)p).ToArray();
                key.Shifts = moved.SelectMany(p => Enumerable.Range(3 * origin[p], 3).Select(i => shifts[i])).ToArray();
                out_.Shapes.Add(key);
            }
            return out_;
        }

        /// <summary>Weights as whole numbers that add up to 65535, the strongest first.</summary>
        static void Share(TriangleMesh m, int vertex, Shape out_, int p)
        {
            var all = Enumerable.Range(m.PerVertex * vertex, m.PerVertex).Where(i => m.Weights[i] > 0)
                .OrderByDescending(i => m.Weights[i]).ToArray();
            var sum = all.Sum(i => (double)m.Weights[i]);
            if (all.Length == 0)
            {
                out_.Weights[m.PerVertex * p] = 65535;
                return;
            }
            uint rest = 65535;
            for (var i = all.Length - 1; i >= 0; i--)
            {
                // What rounding leaves over goes to the strongest one.
                var share = i == 0 ? rest : Math.Min(rest, (uint)Math.Round(m.Weights[all[i]] / sum * 65535));
                rest -= share;
                out_.Weights[m.PerVertex * p + i] = share;
                out_.Bones[m.PerVertex * p + i] = share > 0 ? (uint)m.Bones[all[i]] : 0;
            }
        }
    }
}
