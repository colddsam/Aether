using System.Collections.Generic;
using System.Linq;
using UnityEditor;
using UnityEditor.Animations;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Aether.Editing
{
    /// <summary>The transforms under an object that clips or skinned meshes move. Aether calls them
    /// bones, and things on them are attached to bones.</summary>
    class Rig
    {
        public string Id;
        public GameObject Holder;
        public readonly List<Transform> Bones = new List<Transform>();
        public readonly List<string> Names = new List<string>();
        /// <summary>Where the bones rest, seen from the holder.</summary>
        public readonly List<Matrix4x4> Rests = new List<Matrix4x4>();
        public readonly List<SkinnedMeshRenderer> Skins = new List<SkinnedMeshRenderer>();
        public List<AnimationClip> Clips = new List<AnimationClip>();
        public AnimationClip Active;
        /// <summary>A light or camera that moves by itself. It is its own only bone.</summary>
        public bool IsLamp;

        public string NameOf(Transform bone)
        {
            var i = Bones.IndexOf(bone);
            return i < 0 ? null : Names[i];
        }

        /// <summary>From the mesh of a skin to the holder, at rest.</summary>
        public Matrix4x4 ToRig(SkinnedMeshRenderer skin)
        {
            var binds = skin.sharedMesh != null ? skin.sharedMesh.bindposes : new Matrix4x4[0];
            var bones = skin.bones;
            for (var i = 0; i < bones.Length && i < binds.Length; i++)
            {
                if (bones[i] == null) continue;
                if (bones[i] == Holder.transform) return binds[i];
                var at = Bones.IndexOf(bones[i]);
                if (at >= 0) return Rests[at] * binds[i];
            }
            return Holder.transform.worldToLocalMatrix * skin.transform.localToWorldMatrix;
        }
    }

    static class Rigs
    {
        public const string ShapePrefix = "blendShape.";

        public static bool IsMover(GameObject o) =>
            o.TryGetComponent<Animator>(out _) || o.TryGetComponent<Animation>(out _);

        public static bool IsSkinned(SkinnedMeshRenderer s) => s.bones.Any(b => b != null);

        /// <summary>Finds all rigs in the scene, and which one each of their bones belongs to.
        /// </summary>
        public static List<Rig> Find(IEnumerable<GameObject> all, Ids ids, Dictionary<Transform, Rig> owners,
            List<string> warnings)
        {
            var rigs = new Dictionary<GameObject, Rig>();
            Rig Of(GameObject holder)
            {
                if (!rigs.TryGetValue(holder, out var rig))
                    rigs[holder] = rig = new Rig { Holder = holder, Id = ids.Of(holder) + "/rig" };
                return rig;
            }
            var objects = all.ToList();
            foreach (var o in objects.Where(IsMover)) ReadClips(o, Of(o), warnings);
            foreach (var o in objects)
            {
                if (!o.TryGetComponent<SkinnedMeshRenderer>(out var skin) || skin.sharedMesh == null) continue;
                var bones = skin.bones.Where(b => b != null).ToArray();
                if (bones.Length == 0 && skin.sharedMesh.blendShapeCount == 0) continue;
                var holder = Above(skin.transform, bones);
                if (holder == null) warnings.Add(o.name + ": its bones are all over the scene, so Aether gets it without them.");
                else Of(holder).Skins.Add(skin);
            }
            foreach (var rig in rigs.Values.ToList())
            {
                Collect(rig, owners);
                if (rig.Bones.Count == 0 && rig.Skins.Count == 0 && rig.Clips.Count == 0) rigs.Remove(rig.Holder);
            }
            return rigs.Values.ToList();
        }

        /// <summary>The object that has all bones below it: the next one that plays clips if
        /// possible.</summary>
        static GameObject Above(Transform skin, Transform[] bones)
        {
            bool HasAll(Transform t) => bones.All(b => b.IsChildOf(t));
            for (var t = skin; t != null; t = t.parent)
                if (IsMover(t.gameObject) && HasAll(t)) return t.gameObject;
            if (bones.Length == 0) return skin.gameObject;
            for (var t = skin.parent; t != null; t = t.parent)
                if (HasAll(t)) return t.gameObject;
            return null;
        }

        static void ReadClips(GameObject o, Rig rig, List<string> warnings)
        {
            var clips = new List<AnimationClip>();
            if (o.TryGetComponent<Animator>(out var animator) && animator.runtimeAnimatorController != null)
            {
                clips.AddRange(animator.runtimeAnimatorController.animationClips);
                if (animator.runtimeAnimatorController is AnimatorController c && c.layers.Length > 0)
                    rig.Active = c.layers[0].stateMachine.defaultState?.motion as AnimationClip;
            }
            if (o.TryGetComponent<Animation>(out var animation))
            {
                clips.AddRange(AnimationUtility.GetAnimationClips(o).Where(c => c != null));
                rig.Active = rig.Active != null ? rig.Active : animation.clip;
            }
            foreach (var clip in clips.Distinct())
            {
                if (!clip.humanMotion) rig.Clips.Add(clip);
                else warnings.Add(clip.name + ": clips for humanoid avatars stay in Unity. Import them as Generic to send them.");
            }
            if (!rig.Clips.Contains(rig.Active)) rig.Active = null;
        }

        static void Collect(Rig rig, Dictionary<Transform, Rig> owners)
        {
            var top = rig.Holder.transform;
            var wanted = new HashSet<Transform>();
            void Want(Transform bone)
            {
                for (var t = bone; t != null && t != top && bone.IsChildOf(top); t = t.parent) wanted.Add(t);
            }
            foreach (var skin in rig.Skins)
                foreach (var bone in skin.bones)
                    if (bone != null) Want(bone);
            var movesItself = false;
            foreach (var clip in rig.Clips)
                foreach (var binding in AnimationUtility.GetCurveBindings(clip))
                {
                    if (binding.path == "") movesItself = true;
                    else if (binding.type == typeof(Transform) && top.Find(binding.path) is Transform moved
                        && !(moved.TryGetComponent<SkinnedMeshRenderer>(out var s) && IsSkinned(s))) Want(moved);
                }
            rig.IsLamp = movesItself && wanted.Count == 0 && rig.Skins.Count == 0
                && (rig.Holder.TryGetComponent<Light>(out _) || rig.Holder.TryGetComponent<Camera>(out _));
            if (rig.IsLamp)
            {
                rig.Bones.Add(top);
                rig.Names.Add(rig.Holder.name);
                rig.Rests.Add(Matrix4x4.TRS(top.localPosition, top.localRotation, top.localScale));
                return;
            }

            var names = new HashSet<string>();
            void Visit(Transform parent)
            {
                foreach (Transform t in parent)
                {
                    if (!wanted.Contains(t) || owners.ContainsKey(t)) continue;
                    // Aether finds bones by their names, so each needs its own.
                    var name = t.name;
                    for (var i = 2; name == "" || !names.Add(name); i++) name = t.name + "." + i;
                    rig.Bones.Add(t);
                    rig.Names.Add(name);
                    owners[t] = rig;
                    Visit(t);
                }
            }
            Visit(top);

            // Meshes know where their bones were when they were bound. The scene may show a pose.
            var rests = new Dictionary<Transform, Matrix4x4>();
            foreach (var skin in rig.Skins)
            {
                var (bones, binds) = (skin.bones, skin.sharedMesh.bindposes);
                var place = top.worldToLocalMatrix * skin.transform.localToWorldMatrix;
                for (var i = 0; i < bones.Length && i < binds.Length; i++)
                    if (bones[i] != null && rests.TryGetValue(bones[i], out var rest))
                    {
                        place = rest * binds[i];
                        break;
                    }
                for (var i = 0; i < bones.Length && i < binds.Length; i++)
                    if (bones[i] != null && !rests.ContainsKey(bones[i])) rests[bones[i]] = place * binds[i].inverse;
            }
            foreach (var t in rig.Bones)
            {
                if (!rests.TryGetValue(t, out var rest))
                {
                    var up = rig.Bones.IndexOf(t.parent);
                    rest = (up < 0 ? Matrix4x4.identity : rig.Rests[up])
                        * Matrix4x4.TRS(t.localPosition, t.localRotation, t.localScale);
                }
                rig.Rests.Add(rest);
            }
        }
    }

    static class Places
    {
        public static Core.Place Of(Transform t) => Of(t.localPosition, t.localRotation, t.localScale);

        static Core.Place Of(Vector3 p, Quaternion r, Vector3 s) => new Core.Place
        {
            Translation = new[] { p.x, p.y, p.z }, Rotation = new[] { r.x, r.y, r.z, r.w },
            Scale = new[] { s.x, s.y, s.z },
        };

        /// <summary>Position, rotation and size. Slanting gets lost.</summary>
        public static Core.Place Of(Matrix4x4 m)
        {
            Vector3 x = m.GetColumn(0), y = m.GetColumn(1), z = m.GetColumn(2);
            var size = new Vector3(x.magnitude, y.magnitude, z.magnitude);
            if (Vector3.Dot(Vector3.Cross(x, y), z) < 0) size.x = -size.x;
            var turn = size.y > 0 && size.z > 0 ? Quaternion.LookRotation(z, y) : Quaternion.identity;
            return Of(m.GetColumn(3), turn, size);
        }

        public static Vector3 Position(Core.Place p) => new Vector3(p.Translation[0], p.Translation[1], p.Translation[2]);
        public static Quaternion Rotation(Core.Place p) =>
            new Quaternion(p.Rotation[0], p.Rotation[1], p.Rotation[2], p.Rotation[3]).normalized;
        public static Vector3 Scale(Core.Place p) => new Vector3(p.Scale[0], p.Scale[1], p.Scale[2]);
        public static Matrix4x4 Matrix(Core.Place p) => Matrix4x4.TRS(Position(p), Rotation(p), Scale(p));

        public static bool IsNear(Matrix4x4 a, Matrix4x4 b)
        {
            for (var i = 0; i < 12; i++)
                if (Mathf.Abs(a[i % 3, i / 3] - b[i % 3, i / 3]) > 1e-4f) return false;
            return true;
        }

        /// <summary>Three columns and a translation.</summary>
        public static float[] Columns(Matrix4x4 m) => Enumerable.Range(0, 12).Select(i => m[i % 3, i / 3]).ToArray();

        public static Matrix4x4 Matrix(float[] columns)
        {
            var m = Matrix4x4.identity;
            for (var i = 0; columns != null && i < 12; i++) m[i % 3, i / 3] = columns[i];
            return m;
        }
    }
}
