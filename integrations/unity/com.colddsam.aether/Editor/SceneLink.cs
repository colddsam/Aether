using System.Collections.Generic;
using System.Linq;
using Aether.Core;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Aether.Editing
{
    /// <summary>The open scene, as the link sees it.</summary>
    class OpenScene : IScene
    {
        public readonly Scene Scene;
        readonly AetherLinked kept;

        public OpenScene(Scene scene) => (Scene, kept) = (scene, Ids.Find(scene, true));

        public bool IsOpen => kept != null && Scene.isLoaded && Scene == SceneManager.GetActiveScene();
        public string App => "Unity " + Application.unityVersion;
        public string FileId => kept.file;

        public Package Read()
        {
            var ids = new Ids(kept);
            var package = Reader.Read(Scene, ids);
            package.FileId = FileId;
            ids.Save();
            return package;
        }

        public List<string> Write(Package news)
        {
            var name = Scene.name == "" ? "Untitled" : ProjectStore.Clean(Scene.name);
            var ids = new Ids(kept);
            var writer = new Writer(news, ids, new ProjectStore("Assets/Aether/" + name, true), Scene, null);
            Undo.IncrementCurrentGroup();
            var group = Undo.GetCurrentGroup();
            Undo.SetCurrentGroupName("Update from Aether");
            try
            {
                writer.Write();
            }
            finally
            {
                // Also if it stops halfway, what is there has to keep its IDs.
                ids.Save();
                Undo.CollapseUndoOperations(group);
            }
            UnityEditor.SceneManagement.EditorSceneManager.MarkSceneDirty(Scene);
            return writer.Warnings;
        }
    }

    /// <summary>One link for the active scene, which lives as long as scripts are not recompiled.
    /// </summary>
    [InitializeOnLoad]
    static class SceneLink
    {
        const string WasLive = "Aether.IsLive";
        static OpenScene scene;
        static readonly Client Client = new Client(Client.AddressFile());

        public static Link Link { get; private set; }
        public static event System.Action Changed;

        static SceneLink()
        {
            EditorApplication.update += Update;
            ObjectChangeEvents.changesPublished += (ref ObjectChangeEventStream _) => Edited();
            Undo.undoRedoPerformed += Edited;
            // Compiling scripts ends the link, so it starts again after it.
            if (SessionState.GetBool(WasLive, false)) EditorApplication.delayCall += () => SetLive(true);
        }

        static double Now => EditorApplication.timeSinceStartup;

        static void Edited() => Link?.Edited(Now);

        /// <summary>The link of the active scene, which becomes linked if it is not yet.</summary>
        static Link Open()
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new AetherException("Stop the game first.");
            if (scene != null && scene.IsOpen) return Link;
            scene = new OpenScene(SceneManager.GetActiveScene());
            return Link = new Link(scene, Client);
        }

        public static void Do(System.Action<Link> what)
        {
            try
            {
                what(Open());
            }
            catch (AetherException e)
            {
                Debug.LogWarning("Aether: " + e.Message);
            }
            Changed?.Invoke();
        }

        public static void SetLive(bool isLive)
        {
            Do(link => link.SetLive(isLive));
            SessionState.SetBool(WasLive, Link != null && Link.IsLive);
        }

        static string shown;

        static void Update()
        {
            if (Link == null || EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling) return;
            if (!scene.IsOpen)
            {
                // Each scene has its own counterpart, so the next one does not go on by itself.
                (Link, scene) = (null, null);
                SessionState.SetBool(WasLive, false);
                Changed?.Invoke();
                return;
            }
            // While something is dragged, each frame would be a change of its own.
            if (GUIUtility.hotControl != 0) return;
            Link.Tick(Now);
            var now = Link.Message + Link.IsBusy + Link.IsLive + Link.Conflicts.Count;
            if (now == shown) return;
            shown = now;
            Changed?.Invoke();
        }

        /// <summary>Writes the scene to a file that Aether opens.</summary>
        public static void Export(string path) => Do(_ =>
        {
            var package = scene.Read();
            Axes.Mirror(package);
            System.IO.File.WriteAllText(path, package.Write());
            foreach (var warning in package.Warnings) Debug.LogWarning("Aether: " + warning);
        });
    }
}
