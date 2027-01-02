using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;

namespace Aether.Core
{
    using Map = Dictionary<string, object>;

    /// <summary>A .wav or .ogg file.</summary>
    public class Sound
    {
        public string Name = "";
        public byte[] Data;

        /// <summary>wav, ogg, or null if Aether cannot play it.</summary>
        public static string Kind(byte[] data)
        {
            bool Has(int at, string text) => data.Length >= at + text.Length
                && text.Select((c, i) => data[at + i] == c).All(same => same);
            return Has(0, "RIFF") && Has(8, "WAVE") ? "wav" : Has(0, "OggS") ? "ogg" : null;
        }
    }

    /// <summary>A script of Aether. It only runs there.</summary>
    public class Script
    {
        public string Name = "";
        /// <summary>Its text, or its nodes, as Aether writes them.</summary>
        public Map Source = new Map();
    }

    /// <summary>Joints, soft bodies, characters and sounds stay as Aether writes them, so that what
    /// Unity has no place for can go back unchanged. This reads and changes single values.</summary>
    public static class Parts
    {
        public static object Get(Map m, string key) => m != null && m.TryGetValue(key, out var value) ? value : null;

        public static Map Inner(Map m, string key) => Get(m, key) as Map ?? new Map();

        public static string Text(Map m, string key) => Get(m, key) as string ?? "";

        public static bool Flag(Map m, string key, bool usual) => Get(m, key) is bool flag ? flag : usual;

        public static float Number(Map m, string key, float usual) => Maybe(m, key) ?? usual;

        public static float? Maybe(Map m, string key) => Get(m, key) is object value && !(value is string) && !(value is bool)
            && value is IConvertible number ? Convert.ToSingle(number, CultureInfo.InvariantCulture) : (float?)null;

        /// <summary>A list of numbers, or `usual` if there is none of that length.</summary>
        public static float[] Vector(Map m, string key, params float[] usual)
        {
            if (Get(m, key) is float[] floats && floats.Length == usual.Length) return (float[])floats.Clone();
            if (!(Get(m, key) is List<object> list) || list.Count != usual.Length) return usual;
            return list.Select(x => Convert.ToSingle(x, CultureInfo.InvariantCulture)).ToArray();
        }

        /// <summary>A copy with other values. What is not named stays.</summary>
        public static Map With(Map old, params (string Key, object Value)[] changes)
        {
            var copy = old != null ? new Map(old) : new Map();
            foreach (var (key, value) in changes) copy[key] = value;
            return copy;
        }

        // ---- axes ----

        static float[] Turned(float[] v, bool isAxis) => isAxis
            // Turning around an axis goes the other way in a mirror.
            ? new[] { 0f - v[0], 0f - v[1], v[2] } : new[] { v[0], v[1], 0f - v[2] };

        /// <summary>Gives a thing new parts, since the old ones may belong to somebody else.</summary>
        public static void Mirror(Thing o)
        {
            if (o.Joint != null)
            {
                var kind = Inner(o.Joint, "kind");
                if (kind.ContainsKey("axis")) kind = With(kind, ("axis", Turned(Vector(kind, "axis", 0, 1, 0), true)));
                o.Joint = With(o.Joint, ("kind", kind), ("anchor", Turned(Vector(o.Joint, "anchor", 0, 0, 0), false)),
                    ("other_anchor", Turned(Vector(o.Joint, "other_anchor", 0, 0, 0), false)));
            }
            var pins = Inner(o.SoftBody, "pins");
            if (pins.ContainsKey("direction"))
                o.SoftBody = With(o.SoftBody, ("pins", With(pins, ("direction", Turned(Vector(pins, "direction", 0, 1, 0), false)))));
        }

        // ---- cloth ----

        /// <summary>Aether says how far cloth gives way per newton, and Unity how stiff it is from
        /// 0 to 1. Both mean the same only at the ends.</summary>
        public static float Stiffness(float compliance) => 1 / (1 + 100 * Math.Max(0, compliance));

        public static float Compliance(float stiffness) =>
            Math.Min(100, (1 / Math.Max(1e-4f, Math.Min(1, stiffness)) - 1) / 100);

        /// <summary>Whether a mesh has a volume, which Unity's cloth cannot keep.</summary>
        public static bool IsClosed(Shape s)
        {
            var sides = new Dictionary<(uint, uint), int>();
            var start = 0;
            foreach (var size in s.FaceSizes)
            {
                for (var i = 0; i < size; i++)
                {
                    uint a = s.FaceVerts[start + i], b = s.FaceVerts[start + (i + 1) % (int)size];
                    sides.TryGetValue((a, b), out var count);
                    sides[(a, b)] = count + 1;
                }
                start += (int)size;
            }
            return sides.Count > 0 && sides.All(p => p.Value == 1 && sides.ContainsKey((p.Key.Item2, p.Key.Item1)));
        }

        /// <summary>The points that `pins` holds, as Aether chooses them. `scale` is that of the
        /// object.</summary>
        public static HashSet<int> Pinned(float[] points, float[] scale, Map pins)
        {
            var count = points.Length / 3;
            var all = Enumerable.Range(0, count);
            float Along(int i, float[] d) => points[3 * i] * d[0] + points[3 * i + 1] * d[1] + points[3 * i + 2] * d[2];
            var type = Text(pins, "type");
            if (count == 0 || type != "side" && type != "corners") return new HashSet<int>();
            if (type == "side")
            {
                var d = Vector(pins, "direction", 0, 1, 0);
                var length = (float)Math.Sqrt(d.Sum(x => x * x));
                if (length > 0) d = d.Select(x => x / length).ToArray();
                float most = all.Max(i => Along(i, d)), least = all.Min(i => Along(i, d));
                return new HashSet<int>(all.Where(i => Along(i, d) >= most - (most - least) * 0.01f - 1e-6f));
            }
            var half = Enumerable.Range(0, 3).Select(a => (all.Max(i => points[3 * i + a]) - all.Min(i => points[3 * i + a])) / 2).ToArray();
            var axes = Enumerable.Range(0, 3).OrderByDescending(a => half[a] * Math.Abs(scale[a])).ToArray();
            var out_ = new HashSet<int>();
            foreach (var (u, v) in new[] { (1, 1), (1, -1), (-1, 1), (-1, -1) })
            {
                var d = new float[3];
                d[axes[0]] = u / Math.Max(1e-9f, half[axes[0]]);
                d[axes[1]] = v / Math.Max(1e-9f, half[axes[1]]);
                var (best, most) = (0, float.NegativeInfinity);
                foreach (var i in all)
                    if (Along(i, d) >= most) (best, most) = (i, Along(i, d));
                out_.Add(best);
            }
            return out_;
        }
    }
}
