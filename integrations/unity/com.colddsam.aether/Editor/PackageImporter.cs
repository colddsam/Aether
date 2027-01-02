using System.IO;
using System.Linq;
using Aether.Core;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEditor.SceneManagement;
using UnityEngine;

namespace Aether.Editing
{
    /// <summary>Turns `.aetherlink` files into prefabs with their meshes, materials and clips
    /// inside.</summary>
    [ScriptedImporter(2, "aetherlink")]
    class PackageImporter : ScriptedImporter
    {
        public override void OnImportAsset(AssetImportContext context)
        {
            var root = new GameObject(Path.GetFileNameWithoutExtension(context.assetPath));
            context.AddObjectToAsset("root", root);
            context.SetMainObject(root);
            try
            {
                var package = Open(context.assetPath);
                var writer = new Writer(package, new Ids(), new ImportStore(context), default, root.transform);
                writer.Write();
                foreach (var warning in package.Warnings.Concat(writer.Warnings).Distinct()) context.LogImportWarning(warning);
            }
            catch (AetherException e)
            {
                context.LogImportError(e.Message);
            }
        }

        static Package Open(string path)
        {
            var package = Package.Read(File.ReadAllText(path));
            Axes.Mirror(package);
            return package;
        }

        const string Menu = "Assets/Create editable prefab from Aether package";

        [MenuItem(Menu, true)]
        static bool CanUnpack() => Selection.activeObject != null
            && AssetDatabase.GetAssetPath(Selection.activeObject).EndsWith(".aetherlink");

        /// <summary>Imported files are read-only, as in all of Unity. This makes files of its own
        /// for everything, and a controller that plays the clips.</summary>
        [MenuItem(Menu)]
        internal static void Unpack()
        {
            var path = AssetDatabase.GetAssetPath(Selection.activeObject);
            var name = Path.GetFileNameWithoutExtension(path);
            var folder = Path.GetDirectoryName(path).Replace('\\', '/');
            var target = AssetDatabase.GenerateUniqueAssetPath(folder + "/" + name + ".prefab");
            var scene = EditorSceneManager.NewPreviewScene();
            try
            {
                var root = new GameObject(name);
                UnityEngine.SceneManagement.SceneManager.MoveGameObjectToScene(root, scene);
                var package = Open(path);
                var store = new ProjectStore(target.Substring(0, target.Length - ".prefab".Length), false);
                var writer = new Writer(package, new Ids(), store, scene, root.transform);
                writer.Write();
                AssetDatabase.SaveAssets();
                Selection.activeObject = PrefabUtility.SaveAsPrefabAsset(root, target);
                foreach (var warning in package.Warnings.Concat(writer.Warnings).Distinct()) Debug.LogWarning(warning);
            }
            catch (AetherException e)
            {
                Debug.LogError(e.Message);
            }
            finally
            {
                EditorSceneManager.ClosePreviewScene(scene);
            }
        }
    }
}
