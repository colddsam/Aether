using System;

namespace Aether.Core
{
    /// <summary>Aether is right-handed and looks along -Z. Unity is left-handed and looks along +Z.
    /// So Z changes its sign, and what was in front stays in front, also for lights and cameras.
    /// Doing it twice changes nothing.</summary>
    public static class Axes
    {
        /// <summary>Turns a package from one side's axes to those of the other.</summary>
        public static void Mirror(Package p)
        {
            foreach (var o in p.Objects)
            {
                Mirror(o.Place);
                Parts.Mirror(o);
                if (o.Mesh != null) Mirror(o.Mesh);
            }
            foreach (var rig in p.Rigs)
            {
                foreach (var bone in rig.Bones) Mirror(bone.Rest);
                foreach (var clip in rig.Clips)
                    foreach (var channel in clip.Channels) Mirror(channel);
            }
        }

        static void Negate(float[] values, int first, int step)
        {
            // Without -0, which would look like a change.
            for (var i = first; i < values.Length; i += step) values[i] = 0f - values[i];
        }

        public static void Mirror(Place p)
        {
            Negate(p.Translation, 2, 3);
            Negate(p.Rotation, 0, 4);
            Negate(p.Rotation, 1, 4);
        }

        public static void Mirror(Channel c)
        {
            if (c.Property == "translation") Negate(c.Values, 2, 3);
            if (c.Property != "rotation") return;
            Negate(c.Values, 0, 4);
            Negate(c.Values, 1, 4);
        }

        public static void Mirror(Shape s)
        {
            Negate(s.Positions, 2, 3);
            foreach (var key in s.Shapes) Negate(key.Shifts, 2, 3);
            if (s.ToRig != null)
                // Both the third row and the third column, so their common value stays.
                foreach (var i in new[] { 2, 5, 11, 6, 7 }) s.ToRig[i] = 0f - s.ToRig[i];
            // In a mirror, faces run the other way around. The first corner stays the first.
            var start = 0;
            void Swap(float[] list, int first, int width, int a, int b)
            {
                for (var i = first; i < first + width; i++)
                    (list[width * a + i], list[width * b + i]) = (list[width * b + i], list[width * a + i]);
            }
            foreach (var size in s.FaceSizes)
            {
                var count = (int)size - 1;
                if (count > 0) Array.Reverse(s.FaceVerts, start + 1, count);
                for (int a = start + 1, b = start + count; a < b; a++, b--)
                {
                    if (s.Uvs.Length > 0) Swap(s.Uvs, 0, 2, a, b);
                    for (var set = 0; set < s.MoreUvs.Length; set += 2 * s.FaceVerts.Length) Swap(s.MoreUvs, set, 2, a, b);
                    if (s.Colors.Length > 0) Swap(s.Colors, 0, 4, a, b);
                }
                start += (int)size;
            }
        }
    }

    public static class Colors
    {
        /// <summary>What Aether calls the strength of a light is spread over a half sphere by
        /// surfaces there, which Unity leaves out.</summary>
        public const float LightFactor = (float)(1 / Math.PI);

        public static float ToGamma(float c) =>
            c <= 0.0031308f ? 12.92f * c : (float)(1.055 * Math.Pow(c, 1 / 2.4) - 0.055);

        public static float ToLinear(float c) =>
            c <= 0.04045f ? c / 12.92f : (float)Math.Pow((c + 0.055) / 1.055, 2.4);

        static byte Byte(float v) => (byte)Math.Max(0, Math.Min(255, Math.Round(v * 255)));

        /// <summary>Roughness in green and metal in blue become metal in red and smoothness in
        /// alpha, with the plain values worked in. Green gets the shadows of `occlusion`, if there
        /// is one, as HDRP wants it. Pixels are red, green, blue and alpha.</summary>
        public static byte[] ToMask(byte[] pixels, byte[] occlusion, float metallic, float roughness)
        {
            var mask = new byte[pixels.Length];
            for (var i = 0; i + 3 < pixels.Length; i += 4)
            {
                mask[i] = Byte(pixels[i + 2] / 255f * metallic);
                mask[i + 1] = occlusion == null ? (byte)255 : occlusion[i];
                mask[i + 3] = Byte(1 - pixels[i + 1] / 255f * roughness);
            }
            return mask;
        }

        /// <summary>The way back. `smoothness` and `metallic` are what the material multiplies.
        /// </summary>
        public static byte[] FromMask(byte[] mask, float metallic, float smoothness)
        {
            var pixels = new byte[mask.Length];
            for (var i = 0; i + 3 < mask.Length; i += 4)
            {
                pixels[i] = 255;
                pixels[i + 1] = Byte(1 - mask[i + 3] / 255f * smoothness);
                pixels[i + 2] = Byte(mask[i] / 255f * metallic);
                pixels[i + 3] = 255;
            }
            return pixels;
        }
    }
}
