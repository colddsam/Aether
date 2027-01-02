using System.Collections.Generic;
using System.IO;
using System.Linq;
using Aether.Core;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;

namespace Aether.Editing
{
    /// <summary>Materials of the three render pipelines. All of them want metal and smoothness in
    /// one image, and multiply the plain values in different ways.</summary>
    static class Materials
    {
        class Names
        {
            public string Shader, Color, ColorMap, Smoothness, Mask, MaskKeyword, Normal, NormalScale, Emissive, EmissiveMap;
            /// <summary>Metal and smoothness of the mask are multiplied with these.</summary>
            public string MaskSmoothness;
            public bool IsHdrp;
        }

        static readonly Names Universal = new Names
        {
            Shader = "Universal Render Pipeline/Lit", Color = "_BaseColor", ColorMap = "_BaseMap",
            Smoothness = "_Smoothness", Mask = "_MetallicGlossMap", MaskKeyword = "_METALLICSPECGLOSSMAP",
            MaskSmoothness = "_Smoothness", Normal = "_BumpMap", NormalScale = "_BumpScale",
            Emissive = "_EmissionColor", EmissiveMap = "_EmissionMap",
        };
        static readonly Names BuiltIn = new Names
        {
            Shader = "Standard", Color = "_Color", ColorMap = "_MainTex", Smoothness = "_Glossiness",
            Mask = "_MetallicGlossMap", MaskKeyword = "_METALLICGLOSSMAP", MaskSmoothness = "_GlossMapScale",
            Normal = "_BumpMap", NormalScale = "_BumpScale", Emissive = "_EmissionColor", EmissiveMap = "_EmissionMap",
        };
        static readonly Names HighDefinition = new Names
        {
            Shader = "HDRP/Lit", Color = "_BaseColor", ColorMap = "_BaseColorMap", Smoothness = "_Smoothness",
            Mask = "_MaskMap", MaskKeyword = "_MASKMAP", Normal = "_NormalMap", NormalScale = "_NormalScale",
            Emissive = "_EmissiveColor", EmissiveMap = "_EmissiveColorMap", IsHdrp = true,
        };
        static readonly Names[] All = { Universal, BuiltIn, HighDefinition };

        public static UnityEngine.Material Default()
        {
            var pipeline = GraphicsSettings.currentRenderPipeline;
            var own = pipeline != null ? pipeline.defaultMaterial : null;
            return own != null ? own : AssetDatabase.GetBuiltinExtraResource<UnityEngine.Material>("Default-Material.mat");
        }

        /// <summary>Whether it is only there because nobody chose one.</summary>
        public static bool IsDefault(UnityEngine.Material m) => m == null || m == Default();

        static Names Present()
        {
            var pipeline = GraphicsSettings.currentRenderPipeline;
            if (pipeline == null) return BuiltIn;
            return pipeline.GetType().Name.StartsWith("HD") ? HighDefinition : Universal;
        }

        public static bool IsHdrp => Present().IsHdrp;

        static UnityEngine.Color ToUnity(float[] c, float factor = 1) => new UnityEngine.Color(
            Colors.ToGamma(c[0] * factor), Colors.ToGamma(c[1] * factor), Colors.ToGamma(c[2] * factor));

        static float[] FromUnity(UnityEngine.Color c) =>
            new[] { Colors.ToLinear(c.r), Colors.ToLinear(c.g), Colors.ToLinear(c.b) };

        public static UnityEngine.Material Write(Core.Material from, Package package, UnityEngine.Material old, Store store,
            List<string> warnings)
        {
            var names = Present();
            var shader = Shader.Find(names.Shader);
            if (shader == null) throw new AetherException("The shader " + names.Shader + " is missing.");
            // Settings that Aether does not know stay as they are.
            var m = old != null && old.shader == shader ? new UnityEngine.Material(old) : new UnityEngine.Material(shader);

            Texture2D Image(string kind, Use use)
            {
                if (!from.Textures.TryGetValue(kind, out var number)) return null;
                if (number >= 0 && number < package.Images.Count)
                    return store.Keep(package.Images[number].Data, "image-" + number + "-" + use, package.Images[number].Name, use);
                warnings.Add(from.Name + ": an image is missing.");
                return null;
            }
            void Keyword(string name, bool isOn)
            {
                if (isOn) m.EnableKeyword(name);
                else m.DisableKeyword(name);
            }

            var color = ToUnity(from.BaseColor);
            color.a = from.Surface == "opaque" ? 1 : Mathf.Clamp01(from.Opacity);
            m.SetColor(names.Color, color);
            SetSurface(m, names, from, old != null && old.shader == shader);
            m.SetTexture(names.ColorMap, Image("base_color", Use.Color));
            m.SetFloat("_Metallic", from.Metallic);
            m.SetFloat(names.Smoothness, 1 - from.Roughness);
            var mask = Mask(from, package, names, store);
            m.SetTexture(names.Mask, mask);
            Keyword(names.MaskKeyword, mask != null);
            // The plain values are worked into the image.
            if (mask != null && names.MaskSmoothness != null) m.SetFloat(names.MaskSmoothness, 1);
            if (mask != null && names.IsHdrp)
                foreach (var range in new[] { "_MetallicRemap", "_SmoothnessRemap", "_AORemap" })
                {
                    m.SetFloat(range + "Min", 0);
                    m.SetFloat(range + "Max", 1);
                }
            var normal = Image("normal", Use.Normal);
            m.SetTexture(names.Normal, normal);
            m.SetFloat(names.NormalScale, from.NormalScale);
            Keyword("_NORMALMAP", normal != null);
            if (names.IsHdrp) Keyword("_NORMALMAP_TANGENT_SPACE", normal != null);
            else
            {
                var occlusion = Image("occlusion", Use.Data);
                m.SetTexture("_OcclusionMap", occlusion);
                Keyword("_OCCLUSIONMAP", occlusion != null);
            }
            var glow = Image("emissive", Use.Color);
            m.SetTexture(names.EmissiveMap, glow);
            Keyword("_EMISSIVE_COLOR_MAP", names.IsHdrp && glow != null);
            // These colours may be brighter than white, which only linear values can say.
            var strength = from.EmissiveStrength;
            var emissive = new UnityEngine.Color(from.Emissive[0] * strength, from.Emissive[1] * strength, from.Emissive[2] * strength);
            m.SetColor(names.Emissive, emissive);
            var glows = emissive.maxColorComponent > 0;
            Keyword("_EMISSION", glows);
            m.globalIlluminationFlags = glows ? MaterialGlobalIlluminationFlags.BakedEmissive
                : MaterialGlobalIlluminationFlags.EmissiveIsBlack;
            return (UnityEngine.Material)store.Keep(m, old, from.Id, from.Name, "mat");
        }

        /// <summary>Opaque, with holes, or see-through. Unity's own editor sets the same values when
        /// somebody chooses one of these.</summary>
        static void SetSurface(UnityEngine.Material m, Names names, Core.Material from, bool isKnown)
        {
            var now = new Core.Material();
            ReadSurface(m, names, now, 1);
            foreach (var name in new[] { "_Cutoff", "_AlphaCutoff" })
                if (m.HasProperty(name)) m.SetFloat(name, from.Cutoff);
            // The user may have chosen other ways to draw the same kind.
            if (isKnown && now.Surface == from.Surface) return;
            bool isBlend = from.Surface == "blend", isMask = from.Surface == "mask";
            void Keyword(string name, bool isOn)
            {
                if (isOn) m.EnableKeyword(name);
                else m.DisableKeyword(name);
            }
            void Set(string name, float value)
            {
                if (m.HasProperty(name)) m.SetFloat(name, value);
            }
            // The plain blending in which what is behind shines through the whole surface.
            var (source, target) = isBlend ? (BlendMode.SrcAlpha, BlendMode.OneMinusSrcAlpha) : (BlendMode.One, BlendMode.Zero);
            Set("_SrcBlend", (float)source);
            Set("_DstBlend", (float)target);
            Set("_ZWrite", isBlend ? 0 : 1);
            if (names == BuiltIn)
            {
                Set("_Mode", isBlend ? 2 : isMask ? 1 : 0);
                Keyword("_ALPHABLEND_ON", isBlend);
                Keyword("_ALPHAPREMULTIPLY_ON", false);
            }
            else
            {
                Set(names.IsHdrp ? "_SurfaceType" : "_Surface", isBlend ? 1 : 0);
                Set(names.IsHdrp ? "_BlendMode" : "_Blend", 0);
                Set(names.IsHdrp ? "_AlphaCutoffEnable" : "_AlphaClip", isMask ? 1 : 0);
                // Otherwise highlights stay as bright as on solid surfaces.
                Set("_BlendModePreserveSpecular", 0);
                Set("_EnableBlendModePreserveSpecularLighting", 0);
                Set("_SrcBlendAlpha", (float)BlendMode.One);
                Set("_DstBlendAlpha", (float)(isBlend ? BlendMode.OneMinusSrcAlpha : BlendMode.Zero));
                Keyword("_SURFACE_TYPE_TRANSPARENT", isBlend);
            }
            Keyword("_ALPHATEST_ON", isMask);
            m.SetOverrideTag("RenderType", isBlend ? "Transparent" : isMask ? "TransparentCutout" : "");
            m.renderQueue = isBlend ? (int)RenderQueue.Transparent : isMask ? (int)RenderQueue.AlphaTest : -1;
            if (!names.IsHdrp) return;
            // HDRP works out the rest itself. The package also works in projects without it.
            var type = System.Type.GetType("UnityEngine.Rendering.HighDefinition.HDMaterial, Unity.RenderPipelines.HighDefinition.Runtime");
            type?.GetMethod("ValidateMaterial", new[] { typeof(UnityEngine.Material) })?.Invoke(null, new object[] { m });
        }

        /// <summary>The way back of <see cref="SetSurface"/>.</summary>
        static void ReadSurface(UnityEngine.Material m, Names names, Core.Material to, float alpha)
        {
            float Number(string name) => m.HasProperty(name) ? m.GetFloat(name) : 0;
            var mode = Number("_Mode");
            var isBlend = names == BuiltIn ? mode >= 2 : Number(names.IsHdrp ? "_SurfaceType" : "_Surface") > 0.5f;
            var isMask = names == BuiltIn ? mode == 1 : Number(names.IsHdrp ? "_AlphaCutoffEnable" : "_AlphaClip") > 0.5f;
            to.Surface = isBlend ? "blend" : isMask ? "mask" : "opaque";
            to.Cutoff = Mathf.Clamp01(Number(names.IsHdrp ? "_AlphaCutoff" : "_Cutoff"));
            to.Opacity = to.Surface == "opaque" ? 1 : Mathf.Clamp01(alpha);
        }

        static Texture2D Mask(Core.Material from, Package package, Names names, Store store)
        {
            byte[] Find(string kind) => from.Textures.TryGetValue(kind, out var number) && number >= 0
                && number < package.Images.Count ? package.Images[number].Data : null;
            byte[] surface = Find("metallic_roughness"), shade = names.IsHdrp ? Find("occlusion") : null;
            if (surface == null && shade == null) return null;
            int width = 0, height = 0;
            var shadePixels = shade == null ? null : Store.Pixels(shade, out width, out height);
            var size = (width, height);
            var pixels = surface == null ? Enumerable.Repeat((byte)255, shadePixels.Length).ToArray()
                : Store.Pixels(surface, out width, out height);
            // One image cannot hold two of different sizes. Shadows in hollows matter least.
            if (size != (width, height)) shadePixels = null;
            var mask = Colors.ToMask(pixels, shadePixels, from.Metallic, from.Roughness);
            return store.Keep(Store.ToPng(mask, width, height), from.Id + "-mask", from.Name + " mask", Use.Data);
        }

        // ---- the way back ----

        /// <summary>Images by file and use, since reading them takes long.</summary>
        static readonly Dictionary<string, byte[]> Known = new Dictionary<string, byte[]>();

        public static Core.Material Read(UnityEngine.Material m, string id, Package package, List<string> warnings)
        {
            var out_ = new Core.Material { Id = id, Name = m.name };
            var names = All.FirstOrDefault(n => n.Shader == m.shader.name)
                // Shaders of others often use the same names.
                ?? All.FirstOrDefault(n => m.HasProperty(n.Color) && m.HasProperty(n.ColorMap));
            if (names == null)
            {
                warnings.Add(m.name + ": its shader " + m.shader.name + " is not known, so Aether gets a plain one.");
                return out_;
            }
            float Number(string name, float usual) => name != null && m.HasProperty(name) ? m.GetFloat(name) : usual;
            void Image(string kind, string property, string use, System.Func<byte[], byte[]> change)
            {
                var texture = m.HasProperty(property) ? m.GetTexture(property) as Texture2D : null;
                if (texture == null) return;
                var data = File_(texture, use, change);
                if (data == null)
                {
                    warnings.Add(m.name + ": the image " + texture.name + " is no PNG or JPEG file, and was left out.");
                    return;
                }
                var number = package.Images.FindIndex(i => ReferenceEquals(i.Data, data));
                if (number < 0)
                {
                    number = package.Images.Count;
                    package.Images.Add(new Image { Name = texture.name, Data = data });
                }
                out_.Textures[kind] = number;
            }

            var color = m.HasProperty(names.Color) ? m.GetColor(names.Color) : UnityEngine.Color.white;
            out_.BaseColor = FromUnity(color).Select(Mathf.Clamp01).ToArray();
            ReadSurface(m, names, out_, color.a);
            Image("base_color", names.ColorMap, "", null);
            out_.Metallic = Mathf.Clamp01(Number("_Metallic", 0));
            out_.Roughness = 1 - Mathf.Clamp01(Number(names.Smoothness, 0.5f));
            var hasMask = m.HasProperty(names.Mask) && m.GetTexture(names.Mask) is Texture2D;
            if (hasMask)
            {
                var smooth = Number(names.MaskSmoothness, 1);
                Image("metallic_roughness", names.Mask, "mask" + smooth, pixels => Colors.FromMask(pixels, 1, smooth));
                if (out_.Textures.ContainsKey("metallic_roughness")) (out_.Metallic, out_.Roughness) = (1, 1);
            }
            Image("normal", names.Normal, "", null);
            out_.NormalScale = Number(names.NormalScale, 1);
            if (names.IsHdrp && hasMask)
                Image("occlusion", names.Mask, "shade", pixels => pixels.Select((_, i) => i % 4 == 3 ? (byte)255 : pixels[i / 4 * 4 + 1]).ToArray());
            else if (!names.IsHdrp) Image("occlusion", "_OcclusionMap", "", null);
            var glows = names.IsHdrp || m.IsKeywordEnabled("_EMISSION");
            var emissive = glows && m.HasProperty(names.Emissive) ? m.GetColor(names.Emissive) : UnityEngine.Color.black;
            var peak = Mathf.Max(1, emissive.maxColorComponent);
            out_.Emissive = new[] { emissive.r / peak, emissive.g / peak, emissive.b / peak };
            out_.EmissiveStrength = peak;
            if (glows) Image("emissive", names.EmissiveMap, "", null);
            return out_;
        }

        /// <summary>The image file of a texture, or null if Aether cannot read it.</summary>
        static byte[] File_(Texture2D texture, string use, System.Func<byte[], byte[]> change)
        {
            var path = AssetDatabase.GetAssetPath(texture);
            var extension = Path.GetExtension(path).ToLowerInvariant();
            if (extension != ".png" && extension != ".jpg" && extension != ".jpeg")
                return Painted(texture, use, change);
            var key = path + "|" + File.GetLastWriteTimeUtc(path).Ticks + "|" + use;
            if (Known.TryGetValue(key, out var data)) return data;
            data = File.ReadAllBytes(path);
            if (change != null)
            {
                var pixels = change(Store.Pixels(data, out var width, out var height));
                data = Store.ToPng(pixels, width, height);
            }
            return Known[key] = data;
        }

        /// <summary>Images inside other files, as far as their pixels can be read.</summary>
        static byte[] Painted(Texture2D texture, string use, System.Func<byte[], byte[]> change)
        {
            if (!texture.isReadable) return null;
            var key = AssetDatabase.GetAssetPath(texture) + "|" + texture.name + "|" + texture.imageContentsHash + "|" + use;
            if (Known.TryGetValue(key, out var data)) return data;
            var pixels = texture.GetPixels32().SelectMany(c => new[] { c.r, c.g, c.b, c.a }).ToArray();
            return Known[key] = Store.ToPng(change == null ? pixels : change(pixels), texture.width, texture.height);
        }
    }
}
