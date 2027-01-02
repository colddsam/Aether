using System;
using System.Collections.Generic;
using System.Linq;
using Aether.Core;
using Unity.Collections;
using UnityEditor;
using UnityEditor.Animations;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace Aether.Editing
{
    /// <summary>Builds or updates objects from a package, which is in Unity's axes already. What
    /// Aether knows nothing of stays as it is.</summary>
    partial class Writer
    {
        const string Step = "Update from Aether";

        readonly Package p;
        readonly Ids ids;
        readonly Store store;
        /// <summary>Holds all objects without a parent, or null for the scene itself.</summary>
        readonly Transform top;
        readonly Scene scene;
        readonly HashSet<string> isNew = new HashSet<string>();
        readonly Dictionary<string, Rig> rigs = new Dictionary<string, Rig>();
        readonly Dictionary<string, UnityEngine.Material> materials = new Dictionary<string, UnityEngine.Material>();
        public readonly List<string> Warnings = new List<string>();

        public Writer(Package p, Ids ids, Store store, Scene scene, Transform top) =>
            (this.p, this.ids, this.store, this.scene, this.top) = (p, ids, store, scene, top);

        public void Write()
        {
            foreach (var m in p.Materials) WriteMaterial(m);
            foreach (var c in p.Collections) Make(c.Id, c.Name, c.Parent == null ? null : ids.Get<GameObject>(c.Parent));
            foreach (var o in p.Objects) Make(o.Id, o.Name, null);
            FindRigs();
            foreach (var r in p.Rigs) WriteBones(r);
            foreach (var o in p.Objects) WriteThing(o);
            foreach (var o in p.Objects) WriteJoint(o);
            foreach (var r in p.Rigs) WriteClips(r);
            foreach (var id in p.Removed) Remove(id);
        }

        // ---- steps that can be undone ----

        T Add<T>(GameObject o) where T : Component => store.CanUndo ? Undo.AddComponent<T>(o) : o.AddComponent<T>();

        T Have<T>(GameObject o) where T : Component => o.TryGetComponent<T>(out var found) ? found : Add<T>(o);

        void Before(Object o)
        {
            if (store.CanUndo) Undo.RecordObject(o, Step);
        }

        void Delete(Object o)
        {
            if (o == null) return;
            if (store.CanUndo) Undo.DestroyObjectImmediate(o);
            else Object.DestroyImmediate(o);
        }

        void Delete<T>(GameObject o) where T : Component
        {
            if (o.TryGetComponent<T>(out var found)) Delete(found);
        }

        /// <summary>Whether Unity allows to move or delete it. Parts of prefabs stay in their place.
        /// </summary>
        bool IsFree(GameObject o) => !store.CanUndo || !PrefabUtility.IsPartOfPrefabInstance(o)
            || PrefabUtility.IsOutermostPrefabInstanceRoot(o) || PrefabUtility.IsAddedGameObjectOverride(o);

        GameObject Create(string name, Transform parent)
        {
            var o = new GameObject(name);
            if (parent == null && scene.IsValid()) SceneManager.MoveGameObjectToScene(o, scene);
            if (parent != null) o.transform.SetParent(parent, false);
            if (store.CanUndo) Undo.RegisterCreatedObjectUndo(o, Step);
            return o;
        }

        void Move(Transform t, Transform parent)
        {
            if (t.parent == parent) return;
            if (!IsFree(t.gameObject))
                Warnings.Add(t.name + ": parts of a prefab cannot get another parent here. Unpack it, or change the prefab.");
            else if (store.CanUndo) Undo.SetTransformParent(t, parent, false, Step);
            else t.SetParent(parent, false);
        }

        void Put(Transform t, Place place)
        {
            Before(t);
            (t.localPosition, t.localRotation, t.localScale) = (Places.Position(place), Places.Rotation(place), Places.Scale(place));
        }

        // ---- things ----

        GameObject Make(string id, string name, GameObject parent)
        {
            var o = ids.Get<GameObject>(id);
            if (o != null) return o;
            o = Create(name, parent != null ? parent.transform : top);
            ids.Put(id, o);
            isNew.Add(id);
            return o;
        }

        void WriteMaterial(Core.Material m)
        {
            var old = ids.Get<UnityEngine.Material>(m.Id);
            if (old != null && m.Fields.Count > 0 && !m.Fields.Contains("values") && !m.Fields.Contains("surface"))
            {
                // Names of materials are names of files, which others may rely on.
                Warnings.Add(old.name + ": Aether calls this material " + m.Name + " now.");
                return;
            }
            var made = Materials.Write(m, p, old, store, Warnings);
            materials[m.Id] = made;
            ids.Note(m.Id, "vertex_colors", m.UsesVertexColors ? (object)true : null);
            ids.Note(m.Id, "second_uvs", m.SecondUvs.Count > 0 ? string.Join(" ", m.SecondUvs) : null);
            if (m.UsesVertexColors) Warnings.Add(m.Name + ": Unity's own shaders do not show the colours of vertices. The mesh has them.");
            if (m.SecondUvs.Count > 0) Warnings.Add(m.Name + ": Unity puts all its images on the first set of UVs. The mesh has the others.");
            if (made == old) return;
            ids.Put(m.Id, made);
            if (old == null) return;
            // It was inside another file, so the scene takes the new one instead.
            foreach (var renderer in scene.GetRootGameObjects().SelectMany(o => o.GetComponentsInChildren<Renderer>(true)))
            {
                if (!renderer.sharedMaterials.Contains(old)) continue;
                Before(renderer);
                renderer.sharedMaterials = renderer.sharedMaterials.Select(x => x == old ? made : x).ToArray();
            }
        }

        UnityEngine.Material Find(string id)
        {
            if (id == "") return Materials.Default();
            return materials.TryGetValue(id, out var m) ? m : ids.Get<UnityEngine.Material>(id) ?? Materials.Default();
        }

        void WriteThing(Thing o)
        {
            var go = ids.Get<GameObject>(o.Id);
            var fresh = isNew.Contains(o.Id);
            bool Has(string field) => fresh || o.Has(field);
            var owner = rigs.Values.FirstOrDefault(r => !r.IsLamp && r.Bones.Contains(go.transform));
            if (Has("name") && go.name != o.Name && owner == null)
            {
                Before(go);
                go.name = o.Name;
            }
            // An object that is a bone moves as the skeleton says.
            if (Has("parent") && owner == null) Move(go.transform, ParentOf(o));
            if (Has("transform") && owner == null) Put(go.transform, o.Place);
            if (Has("mesh") && !o.IsSameMesh) WriteMesh(o, go);
            if (Has("materials") && go.TryGetComponent<Renderer>(out var renderer) && o.Materials.Count > 0)
            {
                Before(renderer);
                renderer.sharedMaterials = o.Materials.Select(Find).ToArray();
            }
            if (Has("light")) WriteLight(o, go);
            if (Has("camera")) WriteCamera(o.Camera, go);
            if (Has("body") && owner == null) WriteBody(o, go);
            WriteGameplay(o, go, Has);
            if (!Has("visible") || go.activeSelf == o.IsVisible && !go.TryGetComponent<Renderer>(out _)) return;
            Before(go);
            go.SetActive(o.IsVisible);
            if (!o.IsVisible || !go.TryGetComponent(out renderer) || renderer.enabled) return;
            Before(renderer);
            renderer.enabled = true;
        }

        Transform ParentOf(Thing o)
        {
            if (o.Parent == null)
            {
                var group = o.Collections.Select(c => ids.Get<GameObject>(c)).FirstOrDefault(c => c != null);
                return group != null ? group.transform : top;
            }
            var parent = ids.Get<GameObject>(o.Parent);
            if (parent == null) return top;
            if (o.BoneName == null) return parent.transform;
            if (rigs.TryGetValue(o.Parent + "/rig", out var rig) && rig.Names.IndexOf(o.BoneName) is int i && i >= 0) return rig.Bones[i];
            Warnings.Add(o.Name + ": the bone " + o.BoneName + " is missing.");
            return parent.transform;
        }

        void Remove(string id)
        {
            if (ids.Get<GameObject>(id) is GameObject go)
            {
                if (!IsFree(go))
                {
                    Warnings.Add(go.name + ": parts of a prefab cannot be deleted here.");
                    return;
                }
                // What is below it and stays in Aether stays here too.
                foreach (var child in go.transform.Cast<Transform>().ToList())
                    if (!p.Removed.Contains(ids.Known(child.gameObject) ?? "") && rigs.Values.All(r => !r.Bones.Contains(child)))
                        Move(child, go.transform.parent);
                Delete(go);
                return;
            }
            // Files stay, since other scenes may use them.
            ids.Forget(id);
        }

        // ---- meshes ----

        static Vector3[] Vectors(float[] list)
        {
            var out_ = new Vector3[list.Length / 3];
            for (var i = 0; i < out_.Length; i++) out_[i] = new Vector3(list[3 * i], list[3 * i + 1], list[3 * i + 2]);
            return out_;
        }

        void WriteMesh(Thing o, GameObject go)
        {
            if (o.Mesh == null)
            {
                Delete<Cloth>(go);
                Delete<MeshRenderer>(go);
                Delete<MeshFilter>(go);
                Delete<SkinnedMeshRenderer>(go);
                return;
            }
            var m = Geometry.ToTriangles(o.Mesh);
            var rig = o.Rig != null && rigs.TryGetValue(o.Rig, out var found) ? found : null;
            var mesh = new Mesh { name = o.Name };
            // More points than 16 bits can count.
            if (m.Positions.Length / 3 > 65535) mesh.indexFormat = IndexFormat.UInt32;
            mesh.vertices = Vectors(m.Positions);
            mesh.normals = Vectors(m.Normals);
            if (m.Uvs.Length > 0)
                mesh.uv = Enumerable.Range(0, m.Uvs.Length / 2).Select(i => new Vector2(m.Uvs[2 * i], m.Uvs[2 * i + 1])).ToArray();
            for (var set = 0; set < m.MoreUvs.Length / Math.Max(1, 2 * mesh.vertexCount); set++)
                mesh.SetUVs(set + 1, Enumerable.Range(mesh.vertexCount * set, mesh.vertexCount)
                    .Select(i => new Vector2(m.MoreUvs[2 * i], m.MoreUvs[2 * i + 1])).ToList());
            if (m.Colors.Length > 0)
                mesh.SetColors(Enumerable.Range(0, mesh.vertexCount).Select(i =>
                    new Color(m.Colors[4 * i], m.Colors[4 * i + 1], m.Colors[4 * i + 2], m.Colors[4 * i + 3])).ToList());
            mesh.subMeshCount = m.Slots.Count;
            for (var i = 0; i < m.Slots.Count; i++) mesh.SetTriangles(m.Slots[i], i);
            var moves = rig != null && m.Bones.Length > 0;
            if (moves)
            {
                SetWeights(mesh, m);
                if (m.PerVertex > 4 && QualitySettings.skinWeights != SkinWeights.Unlimited)
                    Warnings.Add(o.Name + ": more than four bones move some of its points. Set Skin Weights to Unlimited in the project's "
                        + "Quality settings to see that.");
                var place = Places.Matrix(o.Mesh.ToRig);
                mesh.bindposes = o.Mesh.Joints.Select(j => RestOf(rig, j).inverse * place).ToArray();
            }
            foreach (var (name, _, shifts) in m.Shapes) mesh.AddBlendShapeFrame(name, 100, Vectors(shifts), null, null);
            if (m.Uvs.Length > 0) mesh.RecalculateTangents();
            mesh.RecalculateBounds();
            var old = ids.Get<Mesh>("mesh/" + o.Id);
            mesh = (Mesh)store.Keep(mesh, old, "mesh/" + o.Id, o.Name, "asset");
            ids.Put("mesh/" + o.Id, mesh);

            if (go.TryGetComponent<Cloth>(out _) && (rig == null || !moves && m.Shapes.Count == 0))
            {
                var cloth = Have<SkinnedMeshRenderer>(go);
                Before(cloth);
                cloth.sharedMesh = mesh;
            }
            else if (rig == null || !moves && m.Shapes.Count == 0)
            {
                Delete<SkinnedMeshRenderer>(go);
                var filter = Have<MeshFilter>(go);
                Before(filter);
                filter.sharedMesh = mesh;
                Have<MeshRenderer>(go);
            }
            else
            {
                Delete<MeshRenderer>(go);
                Delete<MeshFilter>(go);
                var skin = Have<SkinnedMeshRenderer>(go);
                Before(skin);
                skin.sharedMesh = mesh;
                skin.bones = moves ? o.Mesh.Joints.Select(j => BoneOf(rig, j)).ToArray() : new Transform[0];
                skin.rootBone = moves ? rig.Holder.transform : null;
                // Seen from the holder, with room for poses that reach further.
                if (moves) skin.localBounds = Around(mesh.bounds, Places.Matrix(o.Mesh.ToRig));
                for (var i = 0; i < m.Shapes.Count; i++) skin.SetBlendShapeWeight(i, 100 * m.Shapes[i].Strength);
            }
            if (!go.TryGetComponent<MeshCollider>(out var collider)) return;
            Before(collider);
            collider.sharedMesh = mesh;
        }

        static Bounds Around(Bounds b, Matrix4x4 m)
        {
            var out_ = new Bounds(m.MultiplyPoint3x4(b.center), Vector3.zero);
            for (var i = 0; i < 8; i++)
                out_.Encapsulate(m.MultiplyPoint3x4(b.center
                    + Vector3.Scale(b.extents, new Vector3((i & 1) * 2 - 1, (i & 2) - 1, (i & 4) / 2 - 1))));
            out_.Expand(out_.size.magnitude * 0.5f);
            return out_;
        }

        static void SetWeights(Mesh mesh, TriangleMesh m)
        {
            // Unity wants the strongest first, and at least one.
            var width = m.PerVertex;
            var rows = Enumerable.Range(0, m.Bones.Length / width).Select(v => Enumerable.Range(width * v, width)
                .Where(i => m.Weights[i] > 0).OrderByDescending(i => m.Weights[i]).DefaultIfEmpty(width * v).ToArray()).ToList();
            using (var each = new NativeArray<byte>(rows.Count, Allocator.Temp))
            using (var all = new NativeArray<BoneWeight1>(rows.Sum(r => r.Length), Allocator.Temp))
            {
                var (sizes, weights, at) = (each, all, 0);
                for (var v = 0; v < rows.Count; v++)
                {
                    sizes[v] = (byte)rows[v].Length;
                    foreach (var i in rows[v]) weights[at++] = new BoneWeight1 { boneIndex = m.Bones[i], weight = m.Weights[i] };
                }
                mesh.SetBoneWeights(sizes, weights);
            }
        }

        static Matrix4x4 RestOf(Rig rig, string bone) =>
            rig.Names.IndexOf(bone) is int i && i >= 0 && !rig.IsLamp ? rig.Rests[i] : Matrix4x4.identity;

        static Transform BoneOf(Rig rig, string bone) =>
            rig.Names.IndexOf(bone) is int i && i >= 0 ? rig.Bones[i] : rig.Holder.transform;

        // ---- skeletons and clips ----

        /// <summary>The skeletons that are there already, under the IDs of their objects.</summary>
        void FindRigs()
        {
            if (!store.CanUndo) return;
            var all = scene.GetRootGameObjects().SelectMany(o => o.GetComponentsInChildren<Transform>(true)).Select(t => t.gameObject);
            foreach (var rig in Rigs.Find(all, ids, new Dictionary<Transform, Rig>(), new List<string>())) rigs[rig.Id] = rig;
        }

        void WriteBones(Skeleton r)
        {
            var holder = ids.Get<GameObject>(r.Object);
            if (holder == null)
            {
                Warnings.Add("A skeleton belongs to an object that is missing.");
                return;
            }
            var known = rigs.TryGetValue(r.Id, out var old);
            if (known && r.Fields.Count > 0 && !r.Fields.Contains("bones")) return;
            var rig = rigs[r.Id] = new Rig { Id = r.Id, Holder = holder };
            if (known)
            {
                rig.Clips.AddRange(old.Clips);
                rig.Skins.AddRange(old.Skins);
                rig.Active = old.Active;
            }
            var isLamp = p.Objects.Any(o => o.Id == r.Object && (o.Light != null || o.Camera != null))
                || known && old.IsLamp;
            if (isLamp && r.Bones.Count == 1 && p.Objects.All(o => o.Rig != r.Id))
            {
                rig.IsLamp = true;
                rig.Bones.Add(holder.transform);
                rig.Names.Add(r.Bones[0].Name);
                rig.Rests.Add(Places.Matrix(r.Bones[0].Rest));
                return;
            }
            foreach (var bone in r.Bones)
            {
                var parent = bone.Parent is int up ? rig.Bones[up] : holder.transform;
                var at = known ? old.Names.IndexOf(bone.Name) : -1;
                var t = at >= 0 ? old.Bones[at] : Create(bone.Name, parent).transform;
                Move(t, parent);
                Put(t, bone.Rest);
                rig.Bones.Add(t);
                rig.Names.Add(bone.Name);
                rig.Rests.Add((bone.Parent is int i ? rig.Rests[i] : Matrix4x4.identity) * Places.Matrix(bone.Rest));
            }
            if (!known) return;
            foreach (var t in old.Bones.Except(rig.Bones).Reverse())
                if (t != null && t.childCount == 0 && t.GetComponents<Component>().Length == 1 && IsFree(t.gameObject)) Delete(t.gameObject);
            // Meshes that did not come along hang on the new places of the bones as on the old ones.
            foreach (var skin in old.Skins.Where(s => p.Objects.All(o => o.Mesh == null || o.Id != ids.Known(s.gameObject))))
            {
                var mesh = skin.sharedMesh;
                if (ids.Known(mesh) == null)
                {
                    Warnings.Add(skin.name + ": its skeleton changed, but its mesh is in a file that was not changed.");
                    continue;
                }
                var (binds, bones) = (mesh.bindposes, skin.bones);
                for (var i = 0; i < bones.Length && i < binds.Length; i++)
                {
                    int was = old.Bones.IndexOf(bones[i]), now = rig.Bones.IndexOf(bones[i]);
                    if (was >= 0 && now >= 0) binds[i] = rig.Rests[now].inverse * old.Rests[was] * binds[i];
                }
                if (store.CanUndo) Undo.RegisterCompleteObjectUndo(mesh, Step);
                mesh.bindposes = binds;
                EditorUtility.SetDirty(mesh);
            }
        }

        void WriteClips(Skeleton r)
        {
            if (!rigs.TryGetValue(r.Id, out var rig)) return;
            var clips = r.Clips.Where(c => r.Fields.Count == 0 || r.Fields.Contains("clip:" + c.Name)).ToList();
            if (clips.Count == 0 && rig.Clips.Count > 0) return;
            var made = new List<AnimationClip>();
            foreach (var clip in clips)
            {
                var id = r.Id + "/clip/" + clip.Name;
                var old = ids.Get<AnimationClip>(id) ?? rig.Clips.Find(c => c.name == clip.Name && ids.Known(c) == null);
                // Clips inside other files cannot change, so they get a successor.
                if (old != null && !(AssetDatabase.GetAssetPath(old).StartsWith("Assets/") && AssetDatabase.IsMainAsset(old))) old = null;
                var target = old != null ? old : new AnimationClip { name = clip.Name, frameRate = 30 };
                if (old != null && store.CanUndo) Undo.RegisterCompleteObjectUndo(old, Step);
                Clips.Write(target, clip, rig, Warnings);
                if (old != null)
                {
                    EditorUtility.SetDirty(old);
                    ids.Put(id, old);
                    continue;
                }
                var settings = AnimationUtility.GetAnimationClipSettings(target);
                settings.loopTime = true;
                AnimationUtility.SetAnimationClipSettings(target, settings);
                target = (AnimationClip)store.Keep(target, null, id, clip.Name, "anim");
                ids.Put(id, target);
                made.Add(target);
            }
            if (rig.Holder.TryGetComponent<Animation>(out _))
            {
                if (made.Count > 0) Warnings.Add(rig.Holder.name + ": add the new clips to its Animation component yourself.");
                return;
            }
            var animator = Have<Animator>(rig.Holder);
            if (made.Count == 0) return;
            var controller = animator.runtimeAnimatorController as AnimatorController;
            if (controller == null)
            {
                if (animator.runtimeAnimatorController != null || (controller = store.NewController(rig.Holder.name)) == null)
                {
                    if (store.CanUndo) Warnings.Add(rig.Holder.name + ": add the new clips to its controller yourself.");
                    return;
                }
                Before(animator);
                animator.runtimeAnimatorController = controller;
            }
            foreach (var clip in made)
            {
                var state = controller.AddMotion(clip);
                if (r.Active != null && ids.Known(clip) == r.Id + "/clip/" + r.Active && r.Fields.Count == 0)
                    controller.layers[0].stateMachine.defaultState = state;
            }
        }

        // ---- lights, cameras and physics ----

        void WriteLight(Thing o, GameObject go)
        {
            if (o.Light == null)
            {
                Delete<UnityEngine.Light>(go);
                return;
            }
            var (l, light) = (o.Light, Have<UnityEngine.Light>(go));
            Before(light);
            light.type = l.Kind == "directional" ? LightType.Directional : l.Kind == "spot" ? LightType.Spot
                : l.Kind != "area" ? LightType.Point : l.IsRound ? LightType.Disc : LightType.Rectangle;
            light.useColorTemperature = false;
            light.color = new Color(Colors.ToGamma(l.Color[0]), Colors.ToGamma(l.Color[1]), Colors.ToGamma(l.Color[2]));
            light.intensity = l.Intensity * Colors.LightFactor;
            if (l.Kind != "directional") light.range = l.Range;
            if (l.Kind == "spot") (light.spotAngle, light.innerSpotAngle) = (l.Angle, l.Angle * (1 - l.Blend));
            if (l.Kind == "area") light.areaSize = l.IsRound ? new Vector2(l.Width / 2, l.Width / 2) : new Vector2(l.Width, l.Height);
            if (l.IsRound && l.Width != l.Height) Warnings.Add(o.Name + ": Unity has no oval lights, so it is round.");
            if (!l.CastsShadow) light.shadows = LightShadows.None;
            else if (light.shadows == LightShadows.None) light.shadows = LightShadows.Soft;
            ids.Note(o.Id, "radius", l.Radius > 0 ? (object)l.Radius : null);
            if (l.Kind == "area") Warnings.Add(o.Name + ": Unity shows area lights only after baking, unless the project uses HDRP.");
            if (Materials.IsHdrp) Warnings.Add("Check how bright lights are: HDRP uses physical units, Aether does not.");
        }

        void WriteCamera(Core.Camera c, GameObject go)
        {
            if (c == null)
            {
                // Others on the object may need it.
                if (go.TryGetComponent<UnityEngine.Camera>(out _)) Delete<UnityEngine.Camera>(go);
                return;
            }
            var camera = Have<UnityEngine.Camera>(go);
            Before(camera);
            (camera.fieldOfView, camera.nearClipPlane, camera.farClipPlane) = (c.Angle, c.Near, c.Far ?? 10000);
            camera.orthographic = c.OrthoHeight != null;
            if (c.OrthoHeight is float height) camera.orthographicSize = height / 2;
        }

        void WriteBody(Thing o, GameObject go)
        {
            var b = o.Body;
            // The capsule of a character is a collider, too, but not one of the body.
            var old = go.GetComponents<Collider>().FirstOrDefault(x => !(x is CharacterController));
            if (b == null)
            {
                Delete(old);
                DropBody(go);
                return;
            }
            var mesh = go.TryGetComponent<MeshFilter>(out var filter) ? filter.sharedMesh
                : go.TryGetComponent<SkinnedMeshRenderer>(out var skin) ? skin.sharedMesh : null;
            var isSolid = b.Kind != "dynamic" && (b.Collider == "mesh" || b.Collider == "auto");
            var type = b.Collider == "box" || mesh == null && b.Collider != "sphere" && b.Collider != "capsule" ? typeof(BoxCollider)
                : b.Collider == "sphere" ? typeof(SphereCollider) : b.Collider == "capsule" ? typeof(CapsuleCollider) : typeof(MeshCollider);
            if (old != null && old.GetType() != type)
            {
                Delete(old);
                old = null;
            }
            var c = old != null ? old : store.CanUndo ? (Collider)Undo.AddComponent(go, type) : (Collider)go.AddComponent(type);
            Before(c);
            switch (c)
            {
                case BoxCollider box when b.Collider == "box":
                    (box.center, box.size) = (Vector3.zero, 2 * new Vector3(b.HalfSize[0], b.HalfSize[1], b.HalfSize[2]));
                    break;
                case SphereCollider sphere: (sphere.center, sphere.radius) = (Vector3.zero, b.Radius); break;
                case CapsuleCollider capsule:
                    (capsule.center, capsule.direction) = (Vector3.zero, 1);
                    (capsule.radius, capsule.height) = (b.Radius, 2 * (b.HalfHeight + b.Radius));
                    break;
                case MeshCollider m:
                    (m.sharedMesh, m.convex) = (mesh, !isSolid);
                    if (b.Collider == "decomposed" || b.Collider == "auto" && !isSolid)
                        Warnings.Add(o.Name + ": Unity wraps its collider in one convex hull, which fills hollows.");
                    break;
            }
            // Unity allows triggers of triangles only if they are convex.
            if (c is MeshCollider trigger && b.IsSensor) trigger.convex = true;
            c.isTrigger = b.IsSensor;
            c.sharedMaterial = Surface(b);
            var isPlain = b.Collider == "box" || b.Collider == "sphere" || b.Collider == "capsule";
            ids.Note(o.Id, "as", isPlain ? null : c.GetType().Name);
            ids.Note(o.Id, "collider", isPlain ? null : b.Collider);
            ids.Note(o.Id, "pieces", b.Collider == "decomposed" ? (object)b.MaxPieces : null);
            ids.Note(o.Id, "gravity", b.GravityScale != 1 && b.GravityScale != 0 ? (object)b.GravityScale : null);
            if (b.GravityScale != 1 && b.GravityScale != 0) Warnings.Add(o.Name + ": Unity knows gravity only as on or off.");
            if (b.Kind == "static")
            {
                DropBody(go);
                return;
            }
            var rb = Have<Rigidbody>(go);
            Before(rb);
            (rb.isKinematic, rb.useGravity) = (b.Kind == "kinematic", b.GravityScale != 0);
            (rb.linearDamping, rb.angularDamping) = (b.LinearDamping, b.AngularDamping);
            if (b.Mass is float mass) rb.mass = mass;
            // Aether works out the mass from the size. Unity does not, so its number stays.
            ids.Note(o.Id, "usual_mass", b.Mass == null ? (object)rb.mass : null);
        }

        PhysicsMaterial Surface(Body b)
        {
            var name = "Surface " + string.Join(" ", new[] { b.Friction, b.StaticFriction, b.Restitution }
                .Select(x => x.ToString("0.###", System.Globalization.CultureInfo.InvariantCulture)));
            var known = ids.Get<PhysicsMaterial>(name);
            if (known != null && (known.dynamicFriction, known.staticFriction, known.bounciness)
                == (b.Friction, b.StaticFriction, b.Restitution)) return known;
            var made = new PhysicsMaterial(name)
                { dynamicFriction = b.Friction, staticFriction = b.StaticFriction, bounciness = b.Restitution };
            made = (PhysicsMaterial)store.Keep(made, null, name, name, "asset");
            ids.Put(name, made);
            return made;
        }
    }
}
