using System.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Aether.Editing
{
    class AetherWindow : EditorWindow
    {
        Vector2 scroll;

        [MenuItem("Window/Aether")]
        static void Open() => GetWindow<AetherWindow>("Aether");

        void OnEnable() => SceneLink.Changed += Repaint;
        void OnDisable() => SceneLink.Changed -= Repaint;

        void OnGUI()
        {
            var link = SceneLink.Link;
            scroll = EditorGUILayout.BeginScrollView(scroll);
            EditorGUILayout.LabelField("Scene", SceneManager.GetActiveScene().name);
            using (new EditorGUI.DisabledScope(link != null && link.IsBusy || EditorApplication.isPlayingOrWillChangePlaymode))
            {
                if (GUILayout.Button(new GUIContent("Send to Aether", "Everything that changed here goes to Aether")))
                    SceneLink.Do(l => l.Send());
                if (GUILayout.Button(new GUIContent("Import changes", "Changes of linked things come here")))
                    SceneLink.Do(l => l.Fetch("shared"));
                if (GUILayout.Button(new GUIContent("Import what is selected in Aether"))) SceneLink.Do(l => l.Fetch("selection"));
                if (GUILayout.Button(new GUIContent("Import the whole scene of Aether"))) SceneLink.Do(l => l.Fetch("all"));
                EditorGUILayout.Space();
                if (GUILayout.Button(new GUIContent("Save as Aether package…", "A file that Aether opens without a connection")))
                {
                    var path = EditorUtility.SaveFilePanel("Save as Aether package", "", SceneManager.GetActiveScene().name, "aetherlink");
                    if (path != "") SceneLink.Export(path);
                }
            }
            var isLive = EditorGUILayout.ToggleLeft(
                new GUIContent("Live link", "Does both by itself shortly after each change"), link != null && link.IsLive);
            if (isLive != (link != null && link.IsLive)) SceneLink.SetLive(isLive);
            if (link != null)
            {
                if (link.Message != "") EditorGUILayout.HelpBox(link.Message, link.IsError ? MessageType.Error : MessageType.None);
                ShowConflicts(link);
                if (link.Warnings.Count > 0) EditorGUILayout.HelpBox(string.Join("\n", link.Warnings.Take(20)), MessageType.Warning);
            }
            EditorGUILayout.EndScrollView();
        }

        static void ShowConflicts(Core.Link link)
        {
            if (link.Conflicts.Count == 0) return;
            EditorGUILayout.LabelField("Changed on both sides", EditorStyles.boldLabel);
            using (new EditorGUI.DisabledScope(link.IsBusy))
            {
                foreach (var one in link.Conflicts.GroupBy(c => (c.Id, c.Name)).Take(20).ToList())
                    Choose(one.Key.Name + ": " + string.Join(", ", one.Select(c => c.Field)), one.Key.Id);
                Choose("All", null);
            }
        }

        static void Choose(string text, string id)
        {
            using (new EditorGUILayout.HorizontalScope())
            {
                GUILayout.Label(text, EditorStyles.wordWrappedLabel);
                if (GUILayout.Button("Use Unity's", GUILayout.ExpandWidth(false))) SceneLink.Do(l => l.Resolve(id, false));
                if (GUILayout.Button("Use Aether's", GUILayout.ExpandWidth(false))) SceneLink.Do(l => l.Resolve(id, true));
            }
        }
    }
}
