using System;
using System.Collections.Generic;
using System.Linq;
using Aether.Core;
using UnityEditor;
using UnityEngine;

namespace Aether.Editing
{
    /// <summary>Clips between Unity's curves, one for each number, and Aether's channels.</summary>
    static class Clips
    {
        /// <summary>A setting of a light or camera: what both sides call it, and how to convert.
        /// </summary>
        class Setting
        {
            public string Property;
            public Type Type;
            public string[] Names;
            public Func<float, float> Read = x => x, Write = x => x;
        }

        static readonly Setting[] Settings =
        {
            new Setting { Property = "light_intensity", Type = typeof(UnityEngine.Light), Names = new[] { "m_Intensity" },
                Read = x => x / Colors.LightFactor, Write = x => x * Colors.LightFactor },
            new Setting { Property = "light_color", Type = typeof(UnityEngine.Light),
                Names = new[] { "m_Color.r", "m_Color.g", "m_Color.b" }, Read = Colors.ToLinear, Write = Colors.ToGamma },
            new Setting { Property = "light_range", Type = typeof(UnityEngine.Light), Names = new[] { "m_Range" } },
            new Setting { Property = "light_angle", Type = typeof(UnityEngine.Light), Names = new[] { "m_SpotAngle" } },
            new Setting { Property = "light_width", Type = typeof(UnityEngine.Light), Names = new[] { "m_AreaSize.x" } },
            new Setting { Property = "light_height", Type = typeof(UnityEngine.Light), Names = new[] { "m_AreaSize.y" } },
            new Setting { Property = "camera_angle", Type = typeof(UnityEngine.Camera), Names = new[] { "field of view" } },
            new Setting { Property = "camera_height", Type = typeof(UnityEngine.Camera), Names = new[] { "orthographic size" },
                Read = x => 2 * x, Write = x => x / 2 },
            new Setting { Property = "camera_near", Type = typeof(UnityEngine.Camera), Names = new[] { "near clip plane" } },
            new Setting { Property = "camera_far", Type = typeof(UnityEngine.Camera), Names = new[] { "far clip plane" } },
        };

        const string Euler = "localEulerAnglesRaw.";
        static readonly string[] Axes = { "x", "y", "z", "w" };

        static string Prefix(string property) => property == "translation" ? "m_LocalPosition."
            : property == "rotation" ? "m_LocalRotation." : "m_LocalScale.";

        public static List<Channel> Read(AnimationClip clip, Rig rig, List<string> warnings)
        {
            var curves = AnimationUtility.GetCurveBindings(clip)
                .ToDictionary(b => (b.path, b.type, b.propertyName), b => AnimationUtility.GetEditorCurve(clip, b));
            var used = new HashSet<(string, Type, string)>();
            var all = new List<Channel>();

            // `numbers` are the curves, and `usual` the values of those that are missing.
            void Add(string target, string property, AnimationCurve[] numbers, Func<int, float> usual,
                Func<Func<int, float, float>, Func<int, float, float>> change = null)
            {
                var present = numbers.Where(c => c != null && c.length > 0).ToList();
                if (present.Count == 0) return;
                float Value(int n, float t) => numbers[n] != null && numbers[n].length > 0 ? numbers[n].Evaluate(t) : usual(n);
                var isStep = present.All(c => c.keys.Take(c.length - 1).All(k => float.IsInfinity(k.outTangent)));
                all.Add(Core.Motion.FromCurves(target, property, change == null ? Value : change(Value),
                    present.SelectMany(c => c.keys).Select(k => k.time), clip.frameRate, isStep && present.Any(c => c.length > 1)));
            }
            AnimationCurve Take(string path, Type type, string name)
            {
                if (!curves.TryGetValue((path, type, name), out var curve)) return null;
                used.Add((path, type, name));
                return curve;
            }

            foreach (var path in curves.Keys.Where(k => k.type == typeof(Transform)).Select(k => k.path).Distinct().ToList())
            {
                var t = rig.Holder.transform.Find(path);
                if (path == "") t = rig.Holder.transform;
                var bone = t == null ? null : rig.NameOf(t);
                if (bone == null) continue;
                AnimationCurve[] Three(string prefix, int count) =>
                    Axes.Take(count).Select(a => Take(path, typeof(Transform), prefix + a)).ToArray();
                Add(bone, "translation", Three(Prefix("translation"), 3), n => t.localPosition[n]);
                Add(bone, "rotation", Three(Prefix("rotation"), 4), n => t.localRotation[n]);
                Add(bone, "rotation", Three(Euler, 3), n => t.localEulerAngles[n],
                    value => (n, at) => Quaternion.Euler(value(0, at), value(1, at), value(2, at))[n]);
                Add(bone, "scale", Three(Prefix("scale"), 3), n => t.localScale[n]);
            }
            var shapes = new HashSet<string>();
            foreach (var key in curves.Keys.Where(k => k.type == typeof(SkinnedMeshRenderer)).ToList())
            {
                if (!key.propertyName.StartsWith(Rigs.ShapePrefix)) continue;
                var curve = Take(key.path, key.type, key.propertyName);
                var name = key.propertyName.Substring(Rigs.ShapePrefix.Length);
                // Meshes that share a shape move together in Aether.
                if (shapes.Add(name))
                    Add(name, "weight", new[] { curve }, _ => 0, value => (n, at) => value(n, at) / 100);
            }
            foreach (var s in Settings.Where(_ => rig.IsLamp))
                Add(rig.Names[0], s.Property, s.Names.Select(n => Take("", s.Type, n)).ToArray(), _ => 1,
                    value => (n, at) => s.Read(value(n, at)));
            var left = curves.Keys.Where(k => !used.Contains(k)).Select(k => k.propertyName.Split('.')[0]).Distinct().ToList();
            if (left.Count > 0) warnings.Add(clip.name + ": Aether cannot move " + string.Join(", ", left) + ".");
            return all;
        }

        static AnimationCurve Curve(Key[] keys) =>
            new AnimationCurve(keys.Select(k => new Keyframe(k.Time, k.Value, k.In, k.Out)).ToArray());

        /// <summary>Replaces what Aether knows of a clip. Other curves and events stay.</summary>
        public static void Write(AnimationClip clip, Clip from, Rig rig, List<string> warnings)
        {
            var top = rig.Holder.transform;
            bool IsOurs(EditorCurveBinding b) => b.type == typeof(Transform)
                || b.type == typeof(SkinnedMeshRenderer) && b.propertyName.StartsWith(Rigs.ShapePrefix)
                || rig.IsLamp && b.path == "" && Settings.Any(s => s.Type == b.type && s.Names.Contains(b.propertyName));
            foreach (var binding in AnimationUtility.GetCurveBindings(clip).Where(IsOurs).ToList())
                AnimationUtility.SetEditorCurve(clip, binding, null);
            void Set(string path, Type type, string name, AnimationCurve curve) =>
                AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve(path, type, name), curve);

            foreach (var c in from.Channels)
            {
                var curves = Core.Motion.ToCurves(c);
                if (c.Property == "weight")
                {
                    var keys = curves[0].Select(k => new Key { Time = k.Time, Value = 100 * k.Value, In = 100 * k.In, Out = 100 * k.Out });
                    var curve = Curve(keys.ToArray());
                    foreach (var skin in rig.Holder.GetComponentsInChildren<SkinnedMeshRenderer>(true))
                        if (skin.sharedMesh != null && skin.sharedMesh.GetBlendShapeIndex(c.Target) >= 0)
                            Set(AnimationUtility.CalculateTransformPath(skin.transform, top), typeof(SkinnedMeshRenderer),
                                Rigs.ShapePrefix + c.Target, curve);
                    continue;
                }
                if (c.Property == "translation" || c.Property == "rotation" || c.Property == "scale")
                {
                    var bone = rig.Names.IndexOf(c.Target);
                    if (bone < 0) continue;
                    var path = AnimationUtility.CalculateTransformPath(rig.Bones[bone], top);
                    for (var n = 0; n < curves.Length; n++) Set(path, typeof(Transform), Prefix(c.Property) + Axes[n], Curve(curves[n]));
                    continue;
                }
                var setting = Settings.FirstOrDefault(s => s.Property == c.Property);
                if (setting == null || !rig.IsLamp)
                {
                    warnings.Add(from.Name + ": Unity cannot move " + c.Property.Replace('_', ' ') + " here.");
                    continue;
                }
                for (var n = 0; n < curves.Length; n++)
                {
                    var keys = curves[n];
                    for (var k = 0; k < keys.Length; k++) keys[k].Value = setting.Write(keys[k].Value);
                    // Converted values have other slopes.
                    for (var k = 0; k + 1 < keys.Length; k++)
                        if (!float.IsInfinity(keys[k].Out))
                            keys[k].Out = keys[k + 1].In = (keys[k + 1].Value - keys[k].Value)
                                / Mathf.Max(1e-6f, keys[k + 1].Time - keys[k].Time);
                    Set("", setting.Type, setting.Names[n], Curve(keys));
                }
            }
        }
    }
}
