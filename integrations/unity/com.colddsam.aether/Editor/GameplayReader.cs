using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Aether.Core;
using UnityEditor;
using UnityEngine;

namespace Aether.Editing
{
    using Map = Dictionary<string, object>;

    /// <summary>Joints, cloth, characters, sounds and scripts. What Aether said about them and Unity
    /// has no place for is in the notes, and goes back as it was.</summary>
    partial class Reader
    {
        const int MostCode = 1 << 20;
        static readonly Dictionary<string, byte[]> KnownSounds = new Dictionary<string, byte[]>();

        static float[] List(Vector3 v) => new[] { v.x, v.y, v.z };

        static bool IsNear(float[] a, float[] b) => a.Zip(b, (x, y) => Mathf.Abs(x - y)).All(d => d <= 1e-4f);

        void ReadGameplay(Thing o, GameObject go)
        {
            var note = ids.Note(o.Id);
            o.Joint = ReadJoint(go, note);
            o.SoftBody = ReadCloth(go, note);
            o.Character = ReadCharacter(go, note);
            o.AudioSource = ReadSource(go, note);
            o.AudioListener = ReadListener(go, note);
            o.Script = ReadScript(go);
        }

        /// <summary>What is known about a part that has no component here, if Unity could not make
        /// one. Otherwise somebody deleted it.</summary>
        static Map Kept(Map note, string part) => note.ContainsKey(part + "_only") ? Parts.Get(note, part) as Map : null;

        // ---- joints ----

        Map ReadJoint(GameObject go, Map note)
        {
            var all = go.GetComponents<Joint>();
            var old = Parts.Get(note, "joint") as Map;
            if (all.Length == 0) return Kept(note, "joint");
            if (all.Length > 1) p.Warnings.Add(go.name + ": only the first of its joints goes to Aether.");
            var joint = all[0];
            var kind = KindOf(joint, Parts.Inner(old, "kind"), note);
            if (kind == null)
            {
                p.Warnings.Add(go.name + ": Aether has no joint like this one, so it stays in Unity.");
                return old;
            }
            string other = null;
            var place = List(joint.connectedAnchor);
            if (joint.connectedBody != null) other = ids.Of(joint.connectedBody.gameObject);
            else if (ids.Get<GameObject>(Parts.Get(old, "other") as string) is GameObject still && !still.TryGetComponent<Rigidbody>(out _))
            {
                // Things that never move are part of the world in Unity.
                other = Parts.Text(old, "other");
                var was = Parts.Vector(old, "other_anchor", 0, 0, 0);
                place = IsNear(List(still.transform.TransformPoint(ToVector(was))), place) ? was
                    : List(still.transform.InverseTransformPoint(joint.connectedAnchor));
            }
            if (Parts.Text(kind, "type") != "distance") place = Parts.Vector(old, "other_anchor", 0, 0, 0);
            return Parts.With(Spring(joint, old, kind), ("kind", kind), ("other", other), ("anchor", List(joint.anchor)),
                ("other_anchor", place));
        }

        static Map KindOf(Joint joint, Map old, Map note)
        {
            var was = Parts.Text(old, "type");
            switch (joint)
            {
                case FixedJoint _: return new Map { ["type"] = "fixed" };
                case HingeJoint h:
                    var hinge = new Map { ["type"] = "revolute", ["axis"] = List(h.axis.sqrMagnitude > 1e-5f ? h.axis : new Vector3(1, 0, 0)) };
                    if (h.useLimits)
                        hinge["limits"] = new[] { Mathf.Clamp(h.limits.min, -180, 180), Mathf.Clamp(h.limits.max, -180, 180) };
                    return hinge;
                case ConfigurableJoint c:
                    bool Moves(ConfigurableJointMotion m) => c.xMotion == m && c.yMotion == m && c.zMotion == m;
                    bool isFree = c.angularXMotion == ConfigurableJointMotion.Free && c.angularYMotion == ConfigurableJointMotion.Free
                        && c.angularZMotion == ConfigurableJointMotion.Free;
                    if (isFree && Moves(ConfigurableJointMotion.Locked)) return new Map { ["type"] = "spherical" };
                    if (!isFree || !Moves(ConfigurableJointMotion.Limited)) return null;
                    var length = c.linearLimit.limit;
                    // Aether measures how far it is at the start if it is not told.
                    var isMeasured = was == "distance" && Parts.Get(old, "length") == null
                        && Mathf.Abs(Parts.Number(note, "joint_length", -1) - length) <= 1e-4f;
                    var rope = new Map { ["type"] = "distance", ["rope"] = was != "distance" || Parts.Flag(old, "rope", false) };
                    if (!isMeasured) rope["length"] = Mathf.Clamp(length, 0, 1e5f);
                    return rope;
                default: return null;
            }
        }

        static Map Spring(Joint joint, Map old, Map kind)
        {
            if (Parts.Text(kind, "type") != "distance" || !(joint is ConfigurableJoint c)) return old;
            var (spring, damper) = Springs(old, Mass(joint));
            if (Mathf.Abs(c.linearLimitSpring.spring - spring) <= 1e-3f * spring
                && Mathf.Abs(c.linearLimitSpring.damper - damper) <= 1e-3f * damper) return old;
            (spring, damper) = (c.linearLimitSpring.spring, c.linearLimitSpring.damper);
            return Parts.With(old, ("compliance", spring > 1e-4f ? 1 / spring : 0),
                ("damping", Mathf.Clamp(damper / Mathf.Max(1e-4f, Mass(joint)), 0, 1e4f)));
        }

        static float Mass(Joint joint) => joint.TryGetComponent<Rigidbody>(out var rb) ? rb.mass : 1;

        /// <summary>Unity's spring and damper for how Aether says that something gives way.</summary>
        public static (float Spring, float Damper) Springs(Map joint, float mass)
        {
            var compliance = Parts.Number(joint, "compliance", 0);
            return compliance > 0 ? (1 / compliance, Parts.Number(joint, "damping", 0) * mass) : (0, 0);
        }

        public static Vector3 ToVector(float[] v) => new Vector3(v[0], v[1], v[2]);

        // ---- cloth ----

        /// <summary>The points of a mesh as cloth sees them, without those that only differ in how
        /// they look.</summary>
        static HashSet<int> Held(Cloth cloth)
        {
            var all = cloth.coefficients;
            return new HashSet<int>(Enumerable.Range(0, all.Length).Where(i => all[i].maxDistance <= 0));
        }

        public static HashSet<int> Pinned(Cloth cloth, Map soft) =>
            Parts.Pinned(Flat(cloth.vertices), List(cloth.transform.localScale), Parts.Inner(soft, "pins"));

        Map ReadCloth(GameObject go, Map note)
        {
            if (!go.TryGetComponent<Cloth>(out var cloth)) return Kept(note, "soft_body");
            var old = Parts.Get(note, "soft_body") as Map;
            object Value(string key, float usual, float now, Func<float, float> toUnity, Func<float, float> toAether)
            {
                // Unity's range is smaller, so a value only changes if somebody changed it here.
                var was = Parts.Number(old, key, usual);
                return Mathf.Abs(toUnity(was) - now) <= 1e-4f ? was : toAether(now);
            }
            float Same(float x) => x;
            var soft = Parts.With(old,
                ("stretch", Value("stretch", 0, cloth.stretchingStiffness, Parts.Stiffness, Parts.Compliance)),
                ("bend", Value("bend", 0.01f, cloth.bendingStiffness, Parts.Stiffness, Parts.Compliance)),
                ("friction", Value("friction", 0.4f, cloth.friction, Mathf.Clamp01, Same)),
                ("damping", Value("damping", 0.2f, cloth.damping, Mathf.Clamp01, Same)));
            var held = Held(cloth);
            if (held.SetEquals(Pinned(cloth, soft))) return soft;
            var corners = new Map { ["type"] = "corners" };
            if (held.SetEquals(Pinned(cloth, new Map { ["pins"] = corners }))) return Parts.With(soft, ("pins", corners));
            if (held.Count == 0) return Parts.With(soft, ("pins", new Map { ["type"] = "none" }));
            p.Warnings.Add(go.name + ": which points of its cloth are held stays in Unity. Aether can hold its corners or one side.");
            return soft;
        }

        // ---- characters ----

        Map ReadCharacter(GameObject go, Map note)
        {
            if (!go.TryGetComponent<CharacterController>(out var c)) return Kept(note, "character");
            if (c.center.sqrMagnitude > 1e-6f)
                p.Warnings.Add(go.name + ": the capsule of a character is in the middle of its object in Aether.");
            var radius = Mathf.Clamp(c.radius, 0.01f, 100);
            var height = Mathf.Clamp(c.height, 2 * radius, 1000);
            return Parts.With(Parts.Get(note, "character") as Map, ("radius", radius), ("height", height),
                ("max_slope_degrees", Mathf.Clamp(c.slopeLimit, 0, 89)), ("step_height", Mathf.Clamp(c.stepOffset, 0, height / 2)));
        }

        // ---- sounds ----

        Map ReadSource(GameObject go, Map note)
        {
            if (!go.TryGetComponent<UnityEngine.AudioSource>(out var s)) return Kept(note, "audio_source");
            if (go.GetComponents<UnityEngine.AudioSource>().Length > 1)
                p.Warnings.Add(go.name + ": only the first of its sounds goes to Aether.");
            var old = Parts.Get(note, "audio_source") as Map;
            var sound = SoundOf(s.clip, Parts.Inner(old, "sound"), Parts.Text(note, "sound_clip"));
            if (sound == null)
            {
                p.Warnings.Add(go.name + ": " + (s.clip == null ? "it plays no file" : s.clip.name + " is no .wav or .ogg file")
                    + ", so Aether does not hear it.");
                return Parts.Text(Parts.Inner(old, "sound"), "type") is string type && type != "" && type != "file" ? old : null;
            }
            float Value(string key, float usual, float now, float most)
            {
                var was = Parts.Number(old, key, usual);
                return Mathf.Abs(Mathf.Clamp(was, 0, most) - now) <= 1e-4f ? was : Mathf.Clamp(now, 0, most);
            }
            var near = Mathf.Clamp(s.minDistance, 0.01f, 1e5f);
            if (s.pitch < 0.05f) p.Warnings.Add(go.name + ": Aether cannot play sounds backwards or stand still.");
            if (s.spatialBlend > 0 && s.spatialBlend < 1) p.Warnings.Add(go.name + ": its sound is either flat or from a place in Aether.");
            return new Map
            {
                ["sound"] = sound, ["volume"] = Value("volume", 1, s.volume, 1), ["pitch"] = Mathf.Clamp(s.pitch, 0.05f, 20),
                ["looped"] = s.loop, ["autoplay"] = s.playOnAwake, ["spatial"] = s.spatialBlend > 0.5f, ["min_distance"] = near,
                ["max_distance"] = Mathf.Clamp(s.maxDistance, near * 1.01f, 1e6f),
                ["doppler"] = Value("doppler", 1, s.dopplerLevel, 5), ["reverb"] = Value("reverb", 0.3f, s.reverbZoneMix, 1.1f),
            };
        }

        /// <summary>What a clip is in Aether: still synthesized if it is the file that came with such
        /// a sound, or else its file.</summary>
        Map SoundOf(AudioClip clip, Map old, string known)
        {
            if (clip == null) return null;
            if (known != "" && ids.Known(clip) == known && Parts.Text(old, "type") is string type && type != "file" && type != "")
                return old;
            var path = AssetDatabase.GetAssetPath(clip);
            if (path == "" || !File.Exists(path)) return null;
            var key = path + "|" + File.GetLastWriteTimeUtc(path).Ticks;
            if (!KnownSounds.TryGetValue(key, out var data)) KnownSounds[key] = data = File.ReadAllBytes(path);
            if (Sound.Kind(data) == null) return null;
            var number = p.Sounds.FindIndex(x => ReferenceEquals(x.Data, data));
            if (number < 0)
            {
                number = p.Sounds.Count;
                p.Sounds.Add(new Sound { Name = clip.name, Data = data });
            }
            return new Map { ["type"] = "file", ["sound"] = number };
        }

        static Map ReadListener(GameObject go, Map note) => !go.TryGetComponent<UnityEngine.AudioListener>(out _) ? null
            : Parts.Get(note, "audio_listener") as Map ?? new Map { ["volume"] = 1 };

        // ---- scripts ----

        int? ReadScript(GameObject go)
        {
            if (!go.TryGetComponent<AetherScript>(out var script)) return null;
            var source = script.graph != "" ? new Map { ["type"] = "graph", ["graph"] = Json.Read(script.graph) }
                : new Map { ["type"] = "code", ["code"] = script.code };
            if (System.Text.Encoding.UTF8.GetByteCount(script.code) > MostCode)
            {
                p.Warnings.Add(go.name + ": its Aether script is longer than 1 MB.");
                return null;
            }
            var text = Json.Write(source);
            var number = p.Scripts.FindIndex(s => s.Name == script.label && Json.Write(s.Source) == text);
            if (number >= 0) return number;
            p.Scripts.Add(new Script { Name = script.label, Source = source });
            return p.Scripts.Count - 1;
        }
    }
}
