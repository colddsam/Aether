using System;
using System.Collections.Generic;
using System.Linq;
using Aether.Core;
using UnityEngine;

namespace Aether.Editing
{
    using Map = Dictionary<string, object>;

    partial class Writer
    {
        /// <summary>Remembers what Aether said. With `isOnly`, there is no component for it here.
        /// </summary>
        void Remember(Thing o, string part, Map value, bool isOnly)
        {
            ids.Note(o.Id, part, value);
            ids.Note(o.Id, part + "_only", value != null && isOnly ? (object)true : null);
        }

        void WriteGameplay(Thing o, GameObject go, Func<string, bool> has)
        {
            // Another mesh needs its points held again.
            if (has("soft_body") || has("mesh") && !o.IsSameMesh && go.TryGetComponent<Cloth>(out _)) WriteCloth(o, go);
            if (has("character")) WriteCharacter(o, go);
            if (has("audio_source")) WriteSource(o, go);
            if (has("audio_listener")) WriteListener(o, go);
            if (has("script")) WriteScript(o, go);
        }

        // ---- joints ----

        static Joint JointOf(GameObject go) =>
            go.GetComponents<Joint>().FirstOrDefault(j => j is FixedJoint || j is HingeJoint || j is ConfigurableJoint);

        /// <summary>Unity does not let go of a body that a joint hangs on. <see cref="WriteJoint"/>
        /// remembers Aether's.</summary>
        bool DropJoints(GameObject go)
        {
            if (JointOf(go) is Joint joint) Delete(joint);
            if (go.GetComponents<Joint>().Length == 0) return true;
            Warnings.Add(go.name + ": a joint that only Unity knows still needs its body, so it got a kinematic one.");
            return false;
        }

        void DropBody(GameObject go)
        {
            if (!go.TryGetComponent<Rigidbody>(out var rb)) return;
            if (DropJoints(go)) Delete(rb);
            else
            {
                Before(rb);
                rb.isKinematic = true;
            }
        }

        /// <summary>After all bodies, since it needs both.</summary>
        void WriteJoint(Thing o)
        {
            var go = ids.Get<GameObject>(o.Id);
            if (go == null || !isNew.Contains(o.Id) && !o.Has("joint") && !o.Has("body")) return;
            var old = JointOf(go);
            // Only the body changed, and the joint is there.
            if (!isNew.Contains(o.Id) && !o.Has("joint") && old != null) return;
            if (o.Joint == null)
            {
                Delete(old);
                Remember(o, "joint", null, false);
                return;
            }
            var hasBody = go.TryGetComponent<Rigidbody>(out var own);
            Remember(o, "joint", o.Joint, !hasBody);
            if (!hasBody)
            {
                Delete(old);
                Warnings.Add(o.Name + ": Unity only has joints for objects that move, so this one stays in Aether.");
                return;
            }
            var kind = Parts.Inner(o.Joint, "kind");
            var name = Parts.Text(kind, "type");
            var type = name == "fixed" ? typeof(FixedJoint) : name == "revolute" ? typeof(HingeJoint) : typeof(ConfigurableJoint);
            if (old != null && old.GetType() != type)
            {
                Delete(old);
                old = null;
            }
            var joint = old != null ? old : (Joint)Add(go, type);
            Before(joint);
            var other = Parts.Get(o.Joint, "other") is string id ? ids.Get<GameObject>(id) : null;
            if (other == null && Parts.Get(o.Joint, "other") != null) Warnings.Add(o.Name + ": what its joint is tied to is not here.");
            var moves = other != null && other.TryGetComponent<Rigidbody>(out var body) ? body : null;
            joint.connectedBody = moves;
            var anchor = Reader.ToVector(Parts.Vector(o.Joint, "anchor", 0, 0, 0));
            joint.anchor = anchor;
            joint.autoConfigureConnectedAnchor = name != "distance";
            var gives = Parts.Number(o.Joint, "compliance", 0) > 0;
            if (gives && name != "distance") Warnings.Add(o.Name + ": its joint does not give way in Unity.");
            switch (joint)
            {
                case HingeJoint hinge:
                    hinge.axis = Reader.ToVector(Parts.Vector(kind, "axis", 1, 0, 0));
                    hinge.useLimits = Parts.Get(kind, "limits") != null;
                    var limits = Parts.Vector(kind, "limits", 0, 0);
                    if (hinge.useLimits) hinge.limits = new JointLimits { min = limits[0], max = limits[1] };
                    break;
                case ConfigurableJoint c:
                    c.angularXMotion = c.angularYMotion = c.angularZMotion = ConfigurableJointMotion.Free;
                    c.xMotion = c.yMotion = c.zMotion = name == "distance" ? ConfigurableJointMotion.Limited : ConfigurableJointMotion.Locked;
                    if (name != "distance") break;
                    var place = Reader.ToVector(Parts.Vector(o.Joint, "other_anchor", 0, 0, 0));
                    var there = other != null ? other.transform.TransformPoint(place) : place;
                    joint.connectedAnchor = moves != null ? place : there;
                    var length = Parts.Maybe(kind, "length") ?? (there - go.transform.TransformPoint(anchor)).magnitude;
                    ids.Note(o.Id, "joint_length", length);
                    c.linearLimit = new SoftJointLimit { limit = length };
                    var (spring, damper) = Reader.Springs(o.Joint, own.mass);
                    c.linearLimitSpring = new SoftJointLimitSpring { spring = spring, damper = damper };
                    if (!Parts.Flag(kind, "rope", false)) Warnings.Add(o.Name + ": its rod is a rope in Unity, which only pulls.");
                    break;
            }
        }

        Component Add(GameObject o, Type type) => store.CanUndo ? UnityEditor.Undo.AddComponent(o, type) : o.AddComponent(type);

        // ---- cloth ----

        void WriteCloth(Thing o, GameObject go)
        {
            go.TryGetComponent<Cloth>(out var cloth);
            var mesh = go.TryGetComponent<MeshFilter>(out var filter) ? filter.sharedMesh
                : go.TryGetComponent<SkinnedMeshRenderer>(out var skin) ? skin.sharedMesh : null;
            var isClosed = o.SoftBody != null && mesh != null && Parts.IsClosed(Reader.ReadMesh(mesh, new List<string>()));
            if (o.SoftBody == null || mesh == null || isClosed)
            {
                Delete(cloth);
                Remember(o, "soft_body", o.SoftBody, true);
                if (isClosed) Warnings.Add(o.Name + ": Unity has no soft bodies with a volume, so it stays stiff there.");
                return;
            }
            if (!go.TryGetComponent<SkinnedMeshRenderer>(out var renderer))
            {
                // Cloth needs this kind of renderer, also without bones.
                var materials = go.TryGetComponent<MeshRenderer>(out var plain) ? plain.sharedMaterials : new UnityEngine.Material[0];
                Delete(plain);
                Delete(filter);
                renderer = Add<SkinnedMeshRenderer>(go);
                (renderer.sharedMesh, renderer.sharedMaterials) = (mesh, materials);
            }
            cloth = cloth != null ? cloth : Add<Cloth>(go);
            Before(cloth);
            float Value(string key, float usual) => Parts.Number(o.SoftBody, key, usual);
            (cloth.stretchingStiffness, cloth.bendingStiffness) =
                (Parts.Stiffness(Value("stretch", 0)), Parts.Stiffness(Value("bend", 0.01f)));
            (cloth.friction, cloth.damping) = (Mathf.Clamp01(Value("friction", 0.4f)), Mathf.Clamp01(Value("damping", 0.2f)));
            var held = Reader.Pinned(cloth, o.SoftBody);
            var all = cloth.coefficients;
            for (var i = 0; i < all.Length; i++) all[i].maxDistance = held.Contains(i) ? 0 : float.MaxValue;
            cloth.coefficients = all;
            Remember(o, "soft_body", o.SoftBody, false);
            Warnings.Add(o.Name + ": Unity's cloth only meets the capsule and sphere colliders that you choose in its Cloth component.");
        }

        // ---- characters ----

        void WriteCharacter(Thing o, GameObject go)
        {
            Remember(o, "character", o.Character, false);
            if (o.Character == null)
            {
                Delete<CharacterController>(go);
                return;
            }
            var c = Have<CharacterController>(go);
            Before(c);
            c.center = Vector3.zero;
            (c.radius, c.height) = (Parts.Number(o.Character, "radius", 0.3f), Parts.Number(o.Character, "height", 1.8f));
            (c.slopeLimit, c.stepOffset) =
                (Parts.Number(o.Character, "max_slope_degrees", 45), Parts.Number(o.Character, "step_height", 0.3f));
            Warnings.Add(o.Name + ": its CharacterController needs a script of yours to move it, also for gravity and to push things.");
        }

        // ---- sounds and scripts ----

        void WriteSource(Thing o, GameObject go)
        {
            if (o.AudioSource == null)
            {
                Delete<UnityEngine.AudioSource>(go);
                Remember(o, "audio_source", null, false);
                ids.Note(o.Id, "sound_clip", null);
                return;
            }
            AudioClip clip = null;
            if (Package.Sound(o.AudioSource) is int number)
            {
                var file = p.Sounds[number];
                clip = store.Keep(file);
                if (clip == null) Warnings.Add(o.Name + ": " + file.Name + " only comes along with the live link or an editable prefab.");
            }
            else Warnings.Add(o.Name + ": Unity cannot synthesize its sound.");
            var s = Have<UnityEngine.AudioSource>(go);
            Before(s);
            s.clip = clip;
            float Value(string key, float usual, float most) => Mathf.Clamp(Parts.Number(o.AudioSource, key, usual), 0, most);
            (s.volume, s.pitch) = (Value("volume", 1, 1), Parts.Number(o.AudioSource, "pitch", 1));
            (s.loop, s.playOnAwake) = (Parts.Flag(o.AudioSource, "looped", false), Parts.Flag(o.AudioSource, "autoplay", true));
            s.spatialBlend = Parts.Flag(o.AudioSource, "spatial", true) ? 1 : 0;
            s.rolloffMode = AudioRolloffMode.Logarithmic;
            (s.minDistance, s.maxDistance) =
                (Parts.Number(o.AudioSource, "min_distance", 1), Parts.Number(o.AudioSource, "max_distance", 50));
            (s.dopplerLevel, s.reverbZoneMix) = (Value("doppler", 1, 5), Value("reverb", 0.3f, 1.1f));
            if (Parts.Number(o.AudioSource, "volume", 1) > 1) Warnings.Add(o.Name + ": Unity plays sounds at most as loud as their file.");
            // Numbers of sounds only mean something in this package.
            var sound = Parts.Inner(o.AudioSource, "sound");
            sound = Parts.Text(sound, "type") == "file" ? new Map { ["type"] = "file" } : Parts.With(sound);
            sound.Remove("rendered");
            Remember(o, "audio_source", Parts.With(o.AudioSource, ("sound", sound)), false);
            string key_ = null;
            if (clip != null)
            {
                key_ = ids.Known(clip) ?? "sound/" + o.Id;
                ids.Put(key_, clip);
            }
            ids.Note(o.Id, "sound_clip", key_);
        }

        void WriteListener(Thing o, GameObject go)
        {
            Remember(o, "audio_listener", o.AudioListener, false);
            if (o.AudioListener == null) Delete<UnityEngine.AudioListener>(go);
            else Have<UnityEngine.AudioListener>(go);
        }

        void WriteScript(Thing o, GameObject go)
        {
            if (!(o.Script is int number))
            {
                Delete<AetherScript>(go);
                return;
            }
            var script = Have<AetherScript>(go);
            Before(script);
            var from = p.Scripts[number];
            (script.label, script.code) = (from.Name, Parts.Text(from.Source, "code"));
            script.graph = Parts.Get(from.Source, "graph") is object graph ? Json.Write(graph) : "";
            Warnings.Add(o.Name + ": its script " + from.Name + " runs in Aether only. Its text is kept with the object.");
        }
    }
}
