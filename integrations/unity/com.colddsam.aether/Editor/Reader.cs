using System;
using System.Collections.Generic;
using System.Linq;
using Aether.Core;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace Aether.Editing
{
    /// <summary>Turns a scene into a package, in Unity's axes.</summary>
    partial class Reader
    {
        readonly Ids ids;
        readonly Package p = new Package();
        readonly Dictionary<Transform, Rig> owners = new Dictionary<Transform, Rig>();
        readonly Dictionary<SkinnedMeshRenderer, Rig> skins = new Dictionary<SkinnedMeshRenderer, Rig>();
        readonly SortedSet<string> strange = new SortedSet<string>(StringComparer.Ordinal);

        Reader(Ids ids) => this.ids = ids;

        public static Package Read(Scene scene, Ids ids)
        {
            var reader = new Reader(ids);
            reader.Read(scene);
            return reader.p;
        }

        static bool IsShown(GameObject o) => !o.TryGetComponent<AetherLinked>(out _)
            && (o.hideFlags & (HideFlags.HideInHierarchy | HideFlags.DontSaveInEditor)) == 0;

        static IEnumerable<GameObject> Below(GameObject o)
        {
            if (!IsShown(o)) yield break;
            yield return o;
            foreach (Transform child in o.transform)
                foreach (var next in Below(child.gameObject)) yield return next;
        }

        void Read(Scene scene)
        {
            (p.App, p.FileName, p.FilePath) = ("Unity " + Application.unityVersion, scene.name, scene.path);
            var all = scene.GetRootGameObjects().SelectMany(Below).ToList();
            var rigs = Rigs.Find(all, ids, owners, p.Warnings);
            foreach (var rig in rigs)
                foreach (var skin in rig.Skins) skins[skin] = rig;
            foreach (var o in all) ReadThing(o);
            foreach (var rig in rigs) ReadRig(rig);
            // Materials that Aether knows stay known while nothing uses them.
            foreach (var (id, material) in ids.All<UnityEngine.Material>()) Use(material);
            p.Present = p.Objects.Select(o => o.Id).Concat(p.Materials.Select(m => m.Id)).Concat(p.Rigs.Select(r => r.Id)).ToList();
            if (strange.Count > 0) p.Warnings.Add("Stays in Unity only: " + string.Join(", ", strange) + ".");
            p.Warnings = p.Warnings.Distinct().ToList();
        }

        string Use(UnityEngine.Material m)
        {
            if (Materials.IsDefault(m)) return "";
            var id = ids.Of(m);
            if (p.Materials.Any(x => x.Id == id)) return id;
            var read = Materials.Read(m, id, p, p.Warnings);
            // Unity's own shaders have no place for these.
            read.UsesVertexColors = ids.Note(id).ContainsKey("vertex_colors");
            if (ids.Note(id).TryGetValue("second_uvs", out var second))
                read.SecondUvs = ((string)second).Split(' ').Where(read.Textures.ContainsKey).ToList();
            p.Materials.Add(read);
            return id;
        }

        static readonly HashSet<Type> Plain = new HashSet<Type>
        {
            typeof(Transform), typeof(MeshFilter), typeof(MeshRenderer), typeof(SkinnedMeshRenderer), typeof(UnityEngine.Light),
            typeof(UnityEngine.Camera), typeof(Animator), typeof(Animation), typeof(Rigidbody), typeof(BoxCollider),
            typeof(SphereCollider), typeof(CapsuleCollider), typeof(MeshCollider), typeof(FixedJoint), typeof(HingeJoint),
            typeof(ConfigurableJoint), typeof(Cloth), typeof(CharacterController), typeof(UnityEngine.AudioSource),
            typeof(UnityEngine.AudioListener), typeof(AetherScript),
        };
        // What the render pipelines add to each light and camera by themselves.
        static readonly HashSet<string> Usual = new HashSet<string>
        {
            "UniversalAdditionalLightData", "UniversalAdditionalCameraData", "HDAdditionalLightData", "HDAdditionalCameraData",
        };

        void ReadThing(GameObject go)
        {
            owners.TryGetValue(go.transform, out var owner);
            go.TryGetComponent<MeshFilter>(out var filter);
            go.TryGetComponent<Renderer>(out var renderer);
            go.TryGetComponent<UnityEngine.Light>(out var light);
            go.TryGetComponent<UnityEngine.Camera>(out var camera);
            var mesh = renderer is SkinnedMeshRenderer s ? s.sharedMesh : renderer is MeshRenderer && filter != null ? filter.sharedMesh : null;
            foreach (var c in go.GetComponents<Component>())
                if (c == null) strange.Add("missing scripts");
                else if (!Plain.Contains(c.GetType()) && !Usual.Contains(c.GetType().Name)) strange.Add(c.GetType().Name);
            // Most bones carry nothing.
            var hasParts = go.TryGetComponent<UnityEngine.AudioSource>(out _) || go.TryGetComponent<UnityEngine.AudioListener>(out _)
                || go.TryGetComponent<CharacterController>(out _) || go.TryGetComponent<AetherScript>(out _);
            if (owner != null && mesh == null && light == null && camera == null && !hasParts)
            {
                if (go.TryGetComponent<Joint>(out _)) p.Warnings.Add(go.name + ": bodies and joints of bones stay in Unity.");
                return;
            }

            var o = new Thing { Id = ids.Of(go), Name = go.name, Place = Places.Of(go.transform) };
            o.IsVisible = go.activeSelf && (renderer == null || renderer.enabled);
            var up = go.transform.parent;
            if (owner != null) (o.Parent, o.BoneName, o.Place) = (ids.Of(owner.Holder), owner.NameOf(go.transform), new Place());
            else if (up != null && owners.TryGetValue(up, out var rig)) (o.Parent, o.BoneName) = (ids.Of(rig.Holder), rig.NameOf(up));
            else if (up != null) o.Parent = ids.Of(up.gameObject);
            if (mesh != null)
            {
                o.Mesh = ReadMesh(mesh, p.Warnings);
                // Without corners there is nothing to see, such as in a mesh of lines.
                if (o.Mesh.FaceSizes.Length == 0) o.Mesh = null;
            }
            if (o.Mesh != null)
            {
                var slots = Math.Max(1, o.Mesh.Slots.Length > 0 ? (int)o.Mesh.Slots.Max() + 1 : 1);
                var materials = renderer.sharedMaterials;
                for (var i = 0; i < slots; i++) o.Materials.Add(i < materials.Length ? Use(materials[i]) : "");
                if (renderer is SkinnedMeshRenderer skin) ReadSkin(o, skin);
                else Unbind(o.Mesh);
            }
            if (light != null) o.Light = ReadLight(light, o.Id);
            if (camera != null) o.Camera = ReadCamera(camera);
            if (owner == null) o.Body = ReadBody(go, mesh, o.Id);
            ReadGameplay(o, go);
            if (owner != null) o.Joint = null;
            p.Objects.Add(o);
        }

        static void Unbind(Shape mesh)
        {
            mesh.Joints.Clear();
            mesh.Shapes.Clear();
            (mesh.HasTies, mesh.Bones, mesh.Weights, mesh.PerVertex) = (false, new uint[0], new uint[0], 4);
        }

        // ---- meshes ----

        static readonly Dictionary<Mesh, (string Version, Shape Shape)> Known = new Dictionary<Mesh, (string, Shape)>();

        public static Shape ReadMesh(Mesh mesh, List<string> warnings)
        {
            var path = AssetDatabase.GetAssetPath(mesh);
            var version = EditorUtility.GetDirtyCount(mesh) + " " + mesh.vertexCount + " " + mesh.bounds
                + (path == "" ? "" : AssetDatabase.GetAssetDependencyHash(path).ToString());
            if (Known.TryGetValue(mesh, out var known) && known.Version == version) return known.Shape.Copy();
            var shape = Geometry.ToPolygons(Triangles(mesh, warnings));
            // The number of bones is not known here. Names come with each object.
            if (path != "") Known[mesh] = (version, shape);
            return shape.Copy();
        }

        static float[] Flat(Vector3[] list)
        {
            var flat = new float[3 * list.Length];
            for (var i = 0; i < list.Length; i++)
                (flat[3 * i], flat[3 * i + 1], flat[3 * i + 2]) = (list[i].x, list[i].y, list[i].z);
            return flat;
        }

        static TriangleMesh Triangles(Mesh mesh, List<string> warnings)
        {
            var count = mesh.vertexCount;
            var m = new TriangleMesh
                { Positions = Flat(mesh.vertices), Normals = Flat(mesh.normals), Uvs = mesh.uv.SelectMany(v => new[] { v.x, v.y }).ToArray() };
            for (var i = 0; i < mesh.subMeshCount; i++)
            {
                var corners = mesh.GetTopology(i) == MeshTopology.Triangles || mesh.GetTopology(i) == MeshTopology.Quads
                    ? mesh.GetIndices(i) : new int[0];
                if (mesh.GetTopology(i) == MeshTopology.Quads)
                    corners = Enumerable.Range(0, corners.Length / 4)
                        .SelectMany(q => new[] { 0, 1, 2, 0, 2, 3 }.Select(k => corners[4 * q + k])).ToArray();
                m.Slots.Add(corners);
            }
            var more = new List<float>();
            for (var set = 1; set < 4; set++)
            {
                var uvs = new List<Vector2>();
                mesh.GetUVs(set, uvs);
                if (uvs.Count != count || count == 0) continue;
                // Sets that are missing in between keep the others in their place.
                while (more.Count < 2 * count * (set - 1)) more.Add(0);
                more.AddRange(uvs.SelectMany(v => new[] { v.x, v.y }));
            }
            m.MoreUvs = more.ToArray();
            m.Colors = mesh.colors.SelectMany(c => new[] { c.r, c.g, c.b, c.a }).ToArray();
            ReadWeights(mesh, m, warnings);
            for (var i = 0; i < mesh.blendShapeCount; i++)
            {
                var frames = mesh.GetBlendShapeFrameCount(i);
                if (frames > 1) warnings.Add(mesh.name + ": only the last frame of the shape " + mesh.GetBlendShapeName(i) + " goes to Aether.");
                var (shifts, normals, tangents) = (new Vector3[count], new Vector3[count], new Vector3[count]);
                mesh.GetBlendShapeFrameVertices(i, frames - 1, shifts, normals, tangents);
                var full = mesh.GetBlendShapeFrameWeight(i, frames - 1);
                var factor = full != 0 ? 100 / full : 1;
                m.Shapes.Add((mesh.GetBlendShapeName(i), 0, Flat(shifts).Select(x => x * factor).ToArray()));
            }
            return m;
        }

        /// <summary>The strongest eight of each point, or four if that is enough.</summary>
        static void ReadWeights(Mesh mesh, TriangleMesh m, List<string> warnings)
        {
            var (sizes, weights) = (mesh.GetBonesPerVertex(), mesh.GetAllBoneWeights());
            if (sizes.Length != mesh.vertexCount || sizes.Length == 0) return;
            var most = 0;
            for (var i = 0; i < sizes.Length; i++) most = Math.Max(most, sizes[i]);
            if (most > 8) warnings.Add(mesh.name + ": Aether moves each point with at most eight bones, so the weakest are left out.");
            m.PerVertex = most > 4 ? 8 : 4;
            (m.Bones, m.Weights) = (new int[m.PerVertex * sizes.Length], new float[m.PerVertex * sizes.Length]);
            var from = 0;
            for (var i = 0; i < sizes.Length; i++)
            {
                // Unity keeps the strongest first.
                for (var k = 0; k < sizes[i] && k < m.PerVertex; k++)
                    (m.Bones[m.PerVertex * i + k], m.Weights[m.PerVertex * i + k]) = (weights[from + k].boneIndex, weights[from + k].weight);
                from += sizes[i];
            }
        }

        void ReadSkin(Thing o, SkinnedMeshRenderer skin)
        {
            var bones = skin.bones;
            if (!skins.TryGetValue(skin, out var rig) || o.Mesh.Bones.Any(b => b >= bones.Length))
            {
                if (rig != null) p.Warnings.Add(o.Name + ": its mesh has more bones than it uses here, so Aether gets it without them.");
                Unbind(o.Mesh);
                return;
            }
            o.Rig = rig.Id;
            // Points that follow a missing bone stay where the skeleton is.
            o.Mesh.Joints = bones.Select(b => b == null || b == rig.Holder.transform ? "" : rig.NameOf(b) ?? "").ToList();
            if (o.Mesh.Bones.Length == 0) o.Mesh.Joints.Clear();
            for (var i = 0; i < o.Mesh.Shapes.Count; i++) o.Mesh.Shapes[i].Rest = skin.GetBlendShapeWeight(i) / 100;
            o.Mesh.HasTies = true;
            if (o.Mesh.Joints.Count == 0) return;
            var place = rig.ToRig(skin);
            o.Mesh.ToRig = Places.Columns(place);
            // Unity draws it where its bones are, no matter where the object is.
            var (top, up) = (rig.Holder.transform.worldToLocalMatrix, skin.transform.parent);
            if (o.BoneName == null && up != null && !Places.IsNear(top * skin.transform.localToWorldMatrix, place))
                o.Place = Places.Of((top * up.localToWorldMatrix).inverse * place);
        }

        // ---- lights, cameras and physics ----

        static float Noted(Dictionary<string, object> note, string key, float usual) =>
            note.TryGetValue(key, out var value) ? Convert.ToSingle(value) : usual;

        Core.Light ReadLight(UnityEngine.Light light, string id)
        {
            var color = light.color;
            if (light.useColorTemperature) color *= Mathf.CorrelatedColorTemperatureToRGB(light.colorTemperature).gamma;
            var l = new Core.Light
            {
                Color = new[] { Colors.ToLinear(color.r), Colors.ToLinear(color.g), Colors.ToLinear(color.b) },
                Intensity = Mathf.Max(0, light.intensity) / Colors.LightFactor, Range = Mathf.Max(1e-3f, light.range),
                Angle = Mathf.Clamp(light.spotAngle, 1, 179),
                Blend = Mathf.Clamp01(1 - light.innerSpotAngle / Mathf.Max(1, light.spotAngle)),
                CastsShadow = light.shadows != LightShadows.None, Radius = Noted(ids.Note(id), "radius", 0),
            };
            switch (light.type)
            {
                case LightType.Directional: case LightType.Box: l.Kind = "directional"; break;
                case LightType.Spot: case LightType.Pyramid: l.Kind = "spot"; break;
                case LightType.Rectangle: case LightType.Tube:
                    (l.Kind, l.Width, l.Height) = ("area", light.areaSize.x, Mathf.Max(0.01f, light.areaSize.y));
                    break;
                case LightType.Disc:
                    (l.Kind, l.IsRound, l.Width, l.Height) = ("area", true, 2 * light.areaSize.x, 2 * light.areaSize.x);
                    break;
                default: l.Kind = "point"; break;
            }
            (l.Width, l.Height) = (Mathf.Clamp(l.Width, 1e-4f, 1e4f), Mathf.Clamp(l.Height, 1e-4f, 1e4f));
            if (light.type == LightType.Box || light.type == LightType.Pyramid || light.type == LightType.Tube)
                p.Warnings.Add(light.name + ": Aether has no such light, and gets the most similar one.");
            if (Materials.IsHdrp) p.Warnings.Add("Check how bright lights are: HDRP uses physical units, Aether does not.");
            return l;
        }

        Core.Camera ReadCamera(UnityEngine.Camera c)
        {
            // Orthographic ones may see behind themselves in Unity.
            var near = Mathf.Max(0.001f, c.nearClipPlane);
            return new Core.Camera
            {
                Angle = Mathf.Clamp(c.fieldOfView, 1, 170), Near = near, Far = Mathf.Max(near + 0.01f, c.farClipPlane),
                OrthoHeight = c.orthographic ? Mathf.Clamp(2 * c.orthographicSize, 1e-3f, 1e6f) : (float?)null,
            };
        }

        Body ReadBody(GameObject go, Mesh shown, string id)
        {
            go.TryGetComponent<Rigidbody>(out var rb);
            var colliders = go.GetComponents<Collider>().Where(c => Plain.Contains(c.GetType())).ToArray();
            if (colliders.Length == 0)
            {
                if (rb != null) p.Warnings.Add(go.name + ": a body made of colliders on other objects stays in Unity.");
                return null;
            }
            var c = colliders[0];
            if (colliders.Length > 1) p.Warnings.Add(go.name + ": only the first of its colliders goes to Aether.");
            if (rb == null && c.attachedRigidbody != null)
            {
                p.Warnings.Add(go.name + ": a collider that is part of another object's body stays in Unity.");
                return null;
            }
            var note = ids.Note(id);
            var b = new Body
            {
                Kind = rb == null ? "static" : rb.isKinematic ? "kinematic" : "dynamic", IsSensor = c.isTrigger,
                Friction = 0.6f, StaticFriction = 0.6f,
            };
            if (rb != null)
            {
                b.Mass = note.ContainsKey("usual_mass") && Noted(note, "usual_mass", 0) == rb.mass ? (float?)null : rb.mass;
                (b.LinearDamping, b.AngularDamping) = (rb.linearDamping, rb.angularDamping);
                var gravity = Noted(note, "gravity", 1);
                b.GravityScale = !rb.useGravity ? 0 : gravity != 0 ? gravity : 1;
            }
            if (c.sharedMaterial is PhysicsMaterial surface)
                (b.Friction, b.StaticFriction, b.Restitution) = (surface.dynamicFriction, surface.staticFriction, surface.bounciness);
            var center = Vector3.zero;
            switch (c)
            {
                case BoxCollider box:
                    (b.Collider, b.HalfSize, center) = ("box", new[] { box.size.x / 2, box.size.y / 2, box.size.z / 2 }, box.center);
                    break;
                case SphereCollider sphere:
                    (b.Collider, b.Radius, center) = ("sphere", sphere.radius, sphere.center);
                    break;
                case CapsuleCollider capsule:
                    (b.Collider, b.Radius) = ("capsule", capsule.radius);
                    b.HalfHeight = Mathf.Max(0, capsule.height / 2 - capsule.radius);
                    // Aether's stand upright.
                    center = capsule.direction == 1 ? capsule.center : Vector3.one;
                    break;
                case MeshCollider m:
                    b.Collider = m.convex ? "convex_hull" : b.Kind == "dynamic" ? "decomposed" : "mesh";
                    if (m.sharedMesh != shown) p.Warnings.Add(go.name + ": Aether uses the mesh that is shown as the collider.");
                    break;
            }
            if (note.TryGetValue("as", out var kind) && (string)kind == c.GetType().Name)
                (b.Collider, b.MaxPieces) = ((string)note["collider"], (int)Noted(note, "pieces", 16));
            else if (center.sqrMagnitude > 1e-6f)
            {
                if (shown != null) b.Collider = "convex_hull";
                p.Warnings.Add(go.name + ": Aether's colliders sit upright in the middle of their object, so this one "
                    + (shown != null ? "follows the mesh." : "is moved there."));
            }
            Limit(b);
            return b;
        }

        /// <summary>Unity allows values that Aether refuses, and would refuse the whole scene for.
        /// </summary>
        static void Limit(Body b)
        {
            float Size(float x) => Mathf.Clamp(Mathf.Abs(x), 1e-4f, 1e5f);
            b.HalfSize = b.HalfSize.Select(Size).ToArray();
            b.Radius = Size(b.Radius);
            b.Friction = Mathf.Clamp(b.Friction, 0, 10);
            b.StaticFriction = Mathf.Clamp(b.StaticFriction, b.Friction, 10);
            b.Restitution = Mathf.Clamp01(b.Restitution);
            (b.LinearDamping, b.AngularDamping) = (Mathf.Clamp(b.LinearDamping, 0, 100), Mathf.Clamp(b.AngularDamping, 0, 100));
            if (b.Mass is float mass) b.Mass = Mathf.Clamp(mass, 1e-4f, 1e8f);
        }

        // ---- skeletons and clips ----

        void ReadRig(Rig rig)
        {
            var out_ = new Skeleton { Id = rig.Id, Object = ids.Of(rig.Holder) };
            for (var i = 0; i < rig.Bones.Count; i++)
            {
                var up = rig.IsLamp ? -1 : rig.Bones.IndexOf(rig.Bones[i].parent);
                var rest = up < 0 ? rig.Rests[i] : rig.Rests[up].inverse * rig.Rests[i];
                out_.Bones.Add(new Bone { Name = rig.Names[i], Parent = up < 0 ? (int?)null : up, Rest = Places.Of(rest) });
            }
            var taken = new HashSet<string>();
            var prefix = rig.Id + "/clip/";
            foreach (var clip in rig.Clips)
            {
                // Files may have got another name than Aether's clip.
                var known = ids.Known(clip);
                var wish = known != null && known.StartsWith(prefix) ? known.Substring(prefix.Length) : clip.name;
                var name = wish;
                for (var i = 2; !taken.Add(name); i++) name = wish + "." + i;
                out_.Clips.Add(new Clip { Name = name, Channels = Clips.Read(clip, rig, p.Warnings) });
                if (clip == rig.Active) out_.Active = name;
            }
            p.Rigs.Add(out_);
        }
    }
}
