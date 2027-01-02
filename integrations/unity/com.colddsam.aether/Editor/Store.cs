using System.Collections.Generic;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.AssetImporters;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Aether.Editing
{
    enum Use { Color, Normal, Data }

    /// <summary>Where new meshes, materials, images and clips go.</summary>
    abstract class Store
    {
        /// <summary>Keeps an asset, and returns the one to refer to. `old` is the one that it
        /// replaces, if there is one.</summary>
        public abstract Object Keep(Object asset, Object old, string id, string name, string extension);
        /// <summary>Keeps a PNG or JPEG file.</summary>
        public abstract Texture2D Keep(byte[] image, string id, string name, Use use);
        /// <summary>Keeps a .wav or .ogg file, or returns null where there can be none.</summary>
        public abstract AudioClip Keep(Core.Sound sound);
        /// <summary>Whether it is the user's scene, or something that is only being built.</summary>
        public abstract bool CanUndo { get; }
        /// <summary>A file for the clips of an animator, or null where there can be none.</summary>
        public abstract AnimatorController NewController(string name);

        public static byte[] Pixels(byte[] image, out int width, out int height)
        {
            var texture = new Texture2D(2, 2, TextureFormat.RGBA32, false, true);
            try
            {
                if (!texture.LoadImage(image)) throw new Core.AetherException("An image cannot be read.");
                (width, height) = (texture.width, texture.height);
                return texture.GetPixels32().SelectMany(c => new[] { c.r, c.g, c.b, c.a }).ToArray();
            }
            finally
            {
                Object.DestroyImmediate(texture);
            }
        }

        public static byte[] ToPng(byte[] pixels, int width, int height)
        {
            var texture = new Texture2D(width, height, TextureFormat.RGBA32, false, true);
            try
            {
                var colors = new Color32[width * height];
                for (var i = 0; i < colors.Length; i++)
                    colors[i] = new Color32(pixels[4 * i], pixels[4 * i + 1], pixels[4 * i + 2], pixels[4 * i + 3]);
                texture.SetPixels32(colors);
                return texture.EncodeToPNG();
            }
            finally
            {
                Object.DestroyImmediate(texture);
            }
        }
    }

    /// <summary>Inside an imported file.</summary>
    class ImportStore : Store
    {
        readonly AssetImportContext context;
        readonly HashSet<string> taken = new HashSet<string>();
        public ImportStore(AssetImportContext context) => this.context = context;
        public override bool CanUndo => false;
        public override AnimatorController NewController(string name) => null;
        /// <summary>Only Unity itself can turn a file into a clip that lasts.</summary>
        public override AudioClip Keep(Core.Sound sound) => null;

        public override Object Keep(Object asset, Object old, string id, string name, string extension)
        {
            asset.name = name;
            // Unity finds parts of a file again by these names.
            var unique = id;
            for (var i = 2; !taken.Add(extension + unique); i++) unique = id + "#" + i;
            context.AddObjectToAsset(extension + ":" + unique, asset);
            return asset;
        }

        public override Texture2D Keep(byte[] image, string id, string name, Use use)
        {
            var texture = new Texture2D(2, 2, TextureFormat.RGBA32, true, use != Use.Color);
            if (!texture.LoadImage(image)) throw new Core.AetherException("The image " + name + " cannot be read.");
            return (Texture2D)Keep(texture, null, id, name, "texture");
        }
    }

    /// <summary>In a folder of the project.</summary>
    class ProjectStore : Store
    {
        readonly string folder;
        public ProjectStore(string folder, bool canUndo) => (this.folder, CanUndo) = (folder, canUndo);
        public override bool CanUndo { get; }
        public override AnimatorController NewController(string name) =>
            AnimatorController.CreateAnimatorControllerAtPath(FreePath(name, "controller"));

        public static string Clean(string name)
        {
            var bad = Path.GetInvalidFileNameChars().Concat("/\\:*?\"<>|").ToArray();
            var clean = string.Concat(name.Select(c => bad.Contains(c) ? '_' : c)).Trim(' ', '.');
            if (clean.Length > 60) clean = clean.Substring(0, 60);
            return clean.Length > 0 ? clean : "Unnamed";
        }

        /// <summary>Linked files of the project change with Aether. Parts of models and files of
        /// packages cannot.</summary>
        static bool CanChange(Object asset) =>
            asset != null && AssetDatabase.GetAssetPath(asset).StartsWith("Assets/") && AssetDatabase.IsMainAsset(asset);

        /// <summary>Unity has to know a folder before something can be created in it.</summary>
        void MakeFolder()
        {
            if (AssetDatabase.IsValidFolder(folder)) return;
            Directory.CreateDirectory(folder);
            AssetDatabase.Refresh();
        }

        string FreePath(string name, string extension)
        {
            MakeFolder();
            return AssetDatabase.GenerateUniqueAssetPath(folder + "/" + Clean(name) + "." + extension);
        }

        public override Object Keep(Object asset, Object old, string id, string name, string extension)
        {
            if (!CanChange(old))
            {
                AssetDatabase.CreateAsset(asset, FreePath(name, extension));
                return asset;
            }
            Undo.RegisterCompleteObjectUndo(old, "Update from Aether");
            asset.name = old.name;
            EditorUtility.CopySerialized(asset, old);
            EditorUtility.SetDirty(old);
            Object.DestroyImmediate(asset);
            return old;
        }

        public override Texture2D Keep(byte[] image, string id, string name, Use use)
        {
            // The same picture is not written twice.
            var extension = image.Length > 1 && image[0] == 0xff ? "jpg" : "png";
            MakeFolder();
            foreach (var file in Directory.GetFiles(folder, "*." + extension))
            {
                var known = file.Replace('\\', '/');
                if (new FileInfo(file).Length == image.Length && File.ReadAllBytes(file).SequenceEqual(image)
                    && AssetImporter.GetAtPath(known) is TextureImporter same && Fits(same, use))
                    return AssetDatabase.LoadAssetAtPath<Texture2D>(known);
            }
            var path = FreePath(name, extension);
            File.WriteAllBytes(path, image);
            AssetDatabase.ImportAsset(path);
            if (AssetImporter.GetAtPath(path) is TextureImporter importer && !Fits(importer, use))
            {
                importer.textureType = use == Use.Normal ? TextureImporterType.NormalMap : TextureImporterType.Default;
                if (use != Use.Normal) importer.sRGBTexture = use == Use.Color;
                importer.SaveAndReimport();
            }
            return AssetDatabase.LoadAssetAtPath<Texture2D>(path);
        }

        public override AudioClip Keep(Core.Sound sound)
        {
            var extension = Core.Sound.Kind(sound.Data);
            if (extension == null) return null;
            MakeFolder();
            foreach (var file in Directory.GetFiles(folder, "*." + extension))
                if (new FileInfo(file).Length == sound.Data.Length && File.ReadAllBytes(file).SequenceEqual(sound.Data))
                    return AssetDatabase.LoadAssetAtPath<AudioClip>(file.Replace('\\', '/'));
            var path = FreePath(sound.Name, extension);
            File.WriteAllBytes(path, sound.Data);
            AssetDatabase.ImportAsset(path);
            return AssetDatabase.LoadAssetAtPath<AudioClip>(path);
        }

        static bool Fits(TextureImporter importer, Use use) => use == Use.Normal
            ? importer.textureType == TextureImporterType.NormalMap
            : importer.textureType == TextureImporterType.Default && importer.sRGBTexture == (use == Use.Color);
    }
}
