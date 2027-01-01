using System;
using System.Collections.Generic;
using System.Linq;
using Aether.Core;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace Aether.Editing
{
    using Map = Dictionary<string, object>;

    /// <summary>Finds things by the ID that Aether knows them under, and the other way around.
    /// </summary>
    class Ids
    {
        const string ObjectName = "Aether link";

        readonly Dictionary<string, Object> things = new Dictionary<string, Object>();
        readonly Dictionary<Object, string> ids = new Dictionary<Object, string>();
        readonly Dictionary<string, Map> notes = new Dictionary<string, Map>();
        /// <summary>Things that were deleted. Undo may bring them back, and then they have to have
        /// the same ID again.</summary>
        readonly List<AetherLinked.Entry> gone = new List<AetherLinked.Entry>();
        /// <summary>Where they are kept, or null for imported files.</summary>
        readonly AetherLinked kept;
        bool isChanged;

        public Ids() { }

        public Ids(AetherLinked kept)
        {
            this.kept = kept;
            foreach (var entry in kept.entries)
            {
                if (entry.thing == null)
                {
                    gone.Add(entry);
                    continue;
                }
                if (things.ContainsKey(entry.id) || ids.ContainsKey(entry.thing)) continue;
                (things[entry.id], ids[entry.thing]) = (entry.thing, entry.id);
                if (!string.IsNullOrEmpty(entry.note)) notes[entry.id] = Json.Read(entry.note) as Map ?? new Map();
            }
        }

        /// <summary>The link of a scene. Makes one if `isNew` allows it.</summary>
        public static AetherLinked Find(Scene scene, bool isNew)
        {
            foreach (var root in scene.GetRootGameObjects())
                if (root.TryGetComponent<AetherLinked>(out var found)) return found;
            if (!isNew) return null;
            var holder = new GameObject(ObjectName) { tag = "EditorOnly", hideFlags = HideFlags.HideInHierarchy };
            SceneManager.MoveGameObjectToScene(holder, scene);
            var made = holder.AddComponent<AetherLinked>();
            made.file = Guid.NewGuid().ToString("N");
            EditorSceneManager.MarkSceneDirty(scene);
            return made;
        }

        public IEnumerable<(string Id, T Thing)> All<T>() where T : Object =>
            things.Where(p => p.Value is T && p.Value != null).Select(p => (p.Key, (T)p.Value)).ToList();

        public T Get<T>(string id) where T : Object =>
            id != null && things.TryGetValue(id, out var thing) && thing != null ? thing as T : null;

        public string Known(Object thing) => ids.TryGetValue(thing, out var id) ? id : null;

        /// <summary>The ID of something. New things get one.</summary>
        public string Of(Object thing)
        {
            if (ids.TryGetValue(thing, out var id)) return id;
            id = Guid.NewGuid().ToString("N");
            Put(id, thing);
            return id;
        }

        public void Put(string id, Object thing)
        {
            if (things.TryGetValue(id, out var old))
            {
                if (ReferenceEquals(old, thing)) return;
                ids.Remove(old);
            }
            if (ids.TryGetValue(thing, out var other)) things.Remove(other);
            gone.RemoveAll(e => e.id == id);
            (things[id], ids[thing], isChanged) = (thing, id, true);
        }

        public void Forget(string id)
        {
            if (!things.TryGetValue(id, out var thing)) return;
            things.Remove(id);
            ids.Remove(thing);
            isChanged = true;
        }

        public Map Note(string id) => notes.TryGetValue(id, out var note) ? note : new Map();

        public void Note(string id, string key, object value)
        {
            if (!notes.TryGetValue(id, out var note)) notes[id] = note = new Map();
            if (value == null) note.Remove(key);
            else note[key] = value;
            isChanged = true;
        }

        /// <summary>Not a step to undo: an ID that Aether has heard of has to stay.</summary>
        public void Save()
        {
            if (!isChanged || kept == null) return;
            // Also what was just deleted, in case undo brings it back.
            kept.entries = things.Select(p => new AetherLinked.Entry
                { id = p.Key, thing = p.Value, note = Note(p.Key).Count > 0 ? Json.Write(Note(p.Key)) : "" })
                .Concat(gone).ToList();
            EditorUtility.SetDirty(kept);
            EditorSceneManager.MarkSceneDirty(kept.gameObject.scene);
            isChanged = false;
        }
    }
}
