using System;
using System.Collections.Generic;
using System.Linq;

namespace Aether.Core
{
    public struct Key
    {
        public float Time, Value;
        /// <summary>Slopes before and after it. Infinite ones keep the value until the next key.
        /// </summary>
        public float In, Out;
    }

    /// <summary>Movement: Aether keeps all numbers of a property together, Unity has a curve for
    /// each of them.</summary>
    public static class Motion
    {
        const float Close = 1e-5f;

        public static int Width(string property)
        {
            switch (property)
            {
                case "rotation": return 4;
                case "translation": case "scale": case "light_color": return 3;
                default: return 1;
            }
        }

        /// <summary>One curve for each number of the channel.</summary>
        public static Key[][] ToCurves(Channel c)
        {
            int width = Width(c.Property), count = c.Times.Length, parts = c.Curve == "cubic" ? 3 : 1;
            if (count == 0 || c.Values.Length != count * width * parts)
                throw new AetherException("A movement in the package is damaged.");
            var values = (float[])c.Values.Clone();
            // A rotation and its negative are the same, but what is between them is not.
            for (var k = 1; k < count && c.Property == "rotation"; k++)
            {
                int now = k * 4 * parts, last = now - 4 * parts, middle = parts == 3 ? 4 : 0;
                var dot = Enumerable.Range(middle, 4).Sum(i => values[now + i] * values[last + i]);
                for (var i = 0; i < 4 * parts && dot < 0; i++) values[now + i] = -values[now + i];
            }
            var curves = new Key[width][];
            for (var n = 0; n < width; n++)
            {
                var keys = curves[n] = new Key[count];
                for (var k = 0; k < count; k++)
                {
                    var at = k * width * parts + n;
                    keys[k].Time = c.Times[k];
                    keys[k].Value = values[parts == 3 ? at + width : at];
                    if (parts == 3) (keys[k].In, keys[k].Out) = (values[at], values[at + 2 * width]);
                    if (c.Curve == "step") keys[k].In = keys[k].Out = float.PositiveInfinity;
                }
                for (var k = 0; k + 1 < count && c.Curve == "linear"; k++)
                    keys[k].Out = keys[k + 1].In =
                        (keys[k + 1].Value - keys[k].Value) / Math.Max(1e-6f, keys[k + 1].Time - keys[k].Time);
            }
            return curves;
        }

        /// <summary>A channel from curves of any kind. `value` gives one number at a time, `times`
        /// are those of all keys, and `isStep` says that nothing moves between them.</summary>
        public static Channel FromCurves(string target, string property, Func<int, float, float> value,
            IEnumerable<float> times, float rate, bool isStep)
        {
            var width = Width(property);
            var keys = times.Select(t => Math.Max(0, t)).Distinct().OrderBy(t => t).ToList();
            if (keys.Count == 0) keys.Add(0);
            var all = new List<float>(keys);
            if (!isStep)
                for (var k = 0; k + 1 < keys.Count; k++)
                {
                    var steps = (int)Math.Ceiling((keys[k + 1] - keys[k]) * Math.Max(1, rate) - 1e-3);
                    for (var i = 1; i < steps; i++) all.Add(keys[k] + (keys[k + 1] - keys[k]) * i / steps);
                }
            all.Sort();
            var rows = all.Select(t => Enumerable.Range(0, width).Select(n => value(n, t)).ToArray()).ToList();
            for (var k = 0; k < rows.Count && property == "rotation"; k++)
            {
                var length = (float)Math.Sqrt(rows[k].Sum(x => x * x));
                if (length < 1e-6f) rows[k] = new float[] { 0, 0, 0, 1 };
                else rows[k] = rows[k].Select(x => x / length).ToArray();
                if (k > 0 && rows[k].Zip(rows[k - 1], (a, b) => a * b).Sum() < 0)
                    rows[k] = rows[k].Select(x => -x).ToArray();
            }
            var kept = isStep ? Enumerable.Range(0, all.Count).ToList() : Needed(all, rows);
            return new Channel
            {
                Target = target, Property = property, Curve = isStep ? "step" : "linear",
                Times = kept.Select(k => all[k]).ToArray(), Values = kept.SelectMany(k => rows[k]).ToArray(),
            };
        }

        /// <summary>Leaves out keys that lie on the line between their neighbours.</summary>
        static List<int> Needed(List<float> times, List<float[]> rows)
        {
            var kept = new List<int> { 0 };
            for (var next = 2; next < rows.Count; next++)
            {
                var from = kept[kept.Count - 1];
                for (var k = from + 1; k < next; k++)
                {
                    var t = (times[k] - times[from]) / (times[next] - times[from]);
                    var fits = Enumerable.Range(0, rows[k].Length).All(n =>
                        Math.Abs(rows[from][n] + (rows[next][n] - rows[from][n]) * t - rows[k][n]) < Close);
                    if (fits) continue;
                    kept.Add(next - 1);
                    break;
                }
            }
            var last = rows.Count - 1;
            // Something that never moves needs one key only.
            var isStill = kept.Count == 1 && rows[last].Zip(rows[0], (a, b) => Math.Abs(a - b)).All(d => d < Close);
            if (last > 0 && !isStill) kept.Add(last);
            return kept;
        }
    }
}
