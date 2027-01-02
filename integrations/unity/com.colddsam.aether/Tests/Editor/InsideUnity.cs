using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Aether.Core;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Aether.Editing.Tests
{
    using Map = Dictionary<string, object>;

    /// <summary>The list of the guide that a computer can check by itself. Start it with
    /// `integrations/unity/check.py`, or from Unity's Test Runner with this package among the
    /// `testables` of the project.</summary>
    public class InsideUnity
    {
        const string Folder = "Assets/AetherCheck", FilePath = Folder + "/level.aetherlink";

        // ---- a small level, in Unity's axes ----

        static Map Parsed(string json) => (Map)Json.Read(json);

        static byte[] Wave()
        {
            var samples = new byte[2 * 4410];
            for (var i = 0; i < samples.Length / 2; i++)
                BitConverter.GetBytes((short)(8000 * Math.Sin(i * 0.06))).CopyTo(samples, 2 * i);
            var out_ = new MemoryStream();
            var w = new BinaryWriter(out_);
            w.Write("RIFF".ToCharArray());
            w.Write(36 + samples.Length);
            w.Write("WAVEfmt ".ToCharArray());
            w.Write(16);
            w.Write((short)1);
            w.Write((short)1);
            w.Write(44100);
            w.Write(88200);
            w.Write((short)2);
            w.Write((short)16);
            w.Write("data".ToCharArray());
            w.Write(samples.Length);
            w.Write(samples);
            return out_.ToArray();
        }

        /// <summary>A sheet of four by four squares that looks at -Z.</summary>
        static Shape Sheet()
        {
            const uint n = 4;
            var s = new Shape();
            s.Positions = Enumerable.Range(0, 25).SelectMany(i => new float[] { i % 5 / 4f, i / 5 / 4f, 0 }).ToArray();
            s.FaceSizes = Enumerable.Repeat(4u, 16).ToArray();
            s.FaceVerts = Enumerable.Range(0, 16).Select(i => (uint)i).Select(i => i / n * 5 + i % n)
                .SelectMany(v => new[] { v, v + 5, v + 6, v + 1 }).ToArray();
            s.Uvs = s.FaceVerts.SelectMany(v => new[] { s.Positions[3 * v], s.Positions[3 * v + 1] }).ToArray();
            return s;
        }

        static Shape Cube()
        {
            var s = new Shape();
            s.Positions = Enumerable.Range(0, 8).SelectMany(i => new float[] { i & 1, i >> 1 & 1, i >> 2 }).ToArray();
            s.FaceSizes = Enumerable.Repeat(4u, 6).ToArray();
            s.FaceVerts = new uint[] { 0, 2, 3, 1, 4, 5, 7, 6, 0, 1, 5, 4, 2, 6, 7, 3, 0, 4, 6, 2, 1, 3, 7, 5 };
            return s;
        }

        /// <summary>A sheet that nine bones hold, eight of them at each point.</summary>
        static Shape Skin()
        {
            var s = Sheet();
            (s.HasTies, s.PerVertex) = (true, 8);
            s.Joints = Enumerable.Range(0, 9).Select(i => "bone" + i).ToList();
            s.Bones = Enumerable.Range(0, 200).Select(i => (uint)((i / 8 + i % 8) % 9)).ToArray();
            s.Weights = Enumerable.Range(0, 200).Select(i => i % 8 == 0 ? 65535u - 7 * 7000 : 7000u).ToArray();
            s.ToRig = new float[] { 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0 };
            return s;
        }

        static Package Level()
        {
            var painted = Sheet();
            painted.Colors = Enumerable.Range(0, 256).Select(i => i % 4 == 3 ? 1f : i % 64 / 64f).ToArray();
            painted.MoreUvs = painted.Uvs.Select(x => x * 2).ToArray();
            var p = new Package { App = "Aether", FileId = "check", FileName = "Level" };
            p.Materials.Add(new Core.Material { Id = "glass", Name = "Glass", Surface = "blend", Opacity = 0.25f, UsesVertexColors = true });
            p.Materials.Add(new Core.Material { Id = "leaf", Name = "Leaf", Surface = "mask", Cutoff = 0.3f, Opacity = 0.9f });
            p.Sounds.Add(new Sound { Name = "Beep", Data = Wave() });
            p.Scripts.Add(new Script { Name = "Open", Source = Parsed("{\"type\":\"code\",\"code\":\"fn start() {}\"}") });
            var body = new Body { Collider = "box", Mass = 2 };
            p.Objects.Add(new Thing { Id = "frame", Name = "Frame", Mesh = Cube(), Materials = { "leaf" }, Body = new Body { Kind = "static", Collider = "box" } });
            p.Objects.Add(new Thing
            {
                Id = "door", Name = "Door", Mesh = painted, Materials = { "glass" }, Body = body, Script = 0,
                Joint = Parsed("{\"kind\":{\"type\":\"revolute\",\"axis\":[0,1,0],\"limits\":[-90,10]},\"other\":\"frame\","
                    + "\"anchor\":[0.5,0,0],\"other_anchor\":[0,0,0],\"compliance\":0.25,\"damping\":1}"),
                AudioSource = Parsed("{\"sound\":{\"type\":\"file\",\"sound\":0},\"volume\":2.5,\"pitch\":1,\"looped\":true,"
                    + "\"autoplay\":true,\"spatial\":true,\"min_distance\":2,\"max_distance\":30,\"doppler\":1,\"reverb\":0.5}"),
            });
            p.Objects.Add(new Thing
            {
                Id = "weight", Name = "Weight", Body = body, Place = new Place { Translation = new float[] { 0, 3, 0 } },
                Joint = Parsed("{\"kind\":{\"type\":\"distance\",\"rope\":true},\"other\":\"door\",\"anchor\":[0,0,0],"
                    + "\"other_anchor\":[0,1,0],\"compliance\":0.01,\"damping\":0.5}"),
            });
            p.Objects.Add(new Thing
            {
                Id = "walker", Name = "Walker", AudioListener = Parsed("{\"volume\":0.5}"),
                Character = Parsed("{\"radius\":0.4,\"height\":2,\"max_slope_degrees\":30,\"step_height\":0.2,"
                    + "\"gravity_scale\":1,\"push_mass\":12}"),
            });
            const string Soft = "{\"mass\":1,\"stretch\":0.001,\"bend\":0.02,\"thickness\":0.02,\"friction\":0.4,\"damping\":0.2,"
                + "\"pressure\":1,\"collide_with_self\":true,\"pins\":{\"type\":\"corners\"}}";
            p.Objects.Add(new Thing { Id = "flag", Name = "Flag", Mesh = Sheet(), SoftBody = Parsed(Soft) });
            p.Objects.Add(new Thing { Id = "jelly", Name = "Jelly", Mesh = Cube(), SoftBody = Parsed(Soft) });
            p.Objects.Add(new Thing { Id = "beast", Name = "Beast" });
            p.Objects.Add(new Thing { Id = "hide", Name = "Hide", Parent = "beast", Rig = "beast/rig", Mesh = Skin() });
            p.Rigs.Add(new Skeleton
            {
                Id = "beast/rig", Object = "beast", Bones = Enumerable.Range(0, 9).Select(i => new Bone
                    { Name = "bone" + i, Parent = i == 0 ? (int?)null : i - 1, Rest = new Place { Translation = new[] { 0, 0.1f, 0 } } }).ToList(),
            });
            return Package.Read(p.Write());
        }

        [SetUp]
        public void Clean()
        {
            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            AssetDatabase.DeleteAsset(Folder);
            AssetDatabase.DeleteAsset("Assets/Aether");
            Directory.CreateDirectory(Folder);
            AssetDatabase.Refresh();
        }

        static T Part<T>(GameObject root, string name) where T : Component
        {
            var found = root.GetComponentsInChildren<Transform>(true).FirstOrDefault(t => t.name == name);
            Assert.IsNotNull(found, name + " is there");
            Assert.IsTrue(found.TryGetComponent<T>(out var part), name + " has a " + typeof(T).Name);
            return part;
        }

        static GameObject Imported()
        {
            var package = Level();
            Axes.Mirror(package);
            File.WriteAllText(FilePath, package.Write());
            AssetDatabase.ImportAsset(FilePath);
            var root = AssetDatabase.LoadAssetAtPath<GameObject>(FilePath);
            Assert.IsNotNull(root, "the file became a prefab");
            return root;
        }

        static OpenScene Written(Package package)
        {
            var scene = new OpenScene(UnityEngine.SceneManagement.SceneManager.GetActiveScene());
            scene.Write(package);
            return scene;
        }

        static GameObject Root(string name) => UnityEngine.SceneManagement.SceneManager.GetActiveScene()
            .GetRootGameObjects().FirstOrDefault(o => o.name == name);

        // ---- files ----

        [Test]
        public void AFileBecomesAPrefab()
        {
            var root = Imported();
            var mesh = Part<MeshFilter>(root, "Door").sharedMesh;
            Assert.AreEqual(32, mesh.GetIndices(0).Length / 3, "triangles");
            Assert.AreEqual(mesh.vertexCount, mesh.colors.Length, "colours");
            var uvs = new List<Vector2>();
            mesh.GetUVs(1, uvs);
            Assert.AreEqual(mesh.vertexCount, uvs.Count, "a second set of UVs");
            Assert.AreEqual(30f, Part<CharacterController>(root, "Walker").slopeLimit, 1e-3f);
            Assert.AreEqual("fn start() {}", Part<AetherScript>(root, "Door").code);
            Part<HingeJoint>(root, "Door");
            var skin = Part<SkinnedMeshRenderer>(root, "Hide");
            Assert.AreEqual(9, skin.bones.Count(b => b != null), "bones");
            Assert.AreEqual(8, (int)skin.sharedMesh.GetBonesPerVertex()[0], "eight for a point");
        }

        [Test]
        public void AnEditablePrefabHasFilesOfItsOwn()
        {
            Selection.activeObject = Imported();
            PackageImporter.Unpack();
            var root = AssetDatabase.LoadAssetAtPath<GameObject>(Folder + "/level.prefab");
            Assert.IsNotNull(root, "the prefab");
            Assert.IsTrue(AssetDatabase.IsMainAsset(Part<MeshFilter>(root, "Door").sharedMesh), "its mesh is a file");
            var clip = Part<UnityEngine.AudioSource>(root, "Door").clip;
            Assert.IsNotNull(clip, "its sound");
            Assert.AreEqual(0.1f, clip.length, 0.01f);
        }

        // ---- the live link, without Aether ----

        [Test]
        public void ASceneReadsAsItWasWritten()
        {
            var scene = Written(Level());
            var (was, now) = (Level(), scene.Read());
            foreach (var o in was.Objects)
            {
                var n = now.Objects.Find(x => x.Id == o.Id);
                Assert.IsNotNull(n, o.Name + " is there");
                foreach (var (what, a, b) in new[] { ("joint", o.Joint, n.Joint), ("soft body", o.SoftBody, n.SoftBody),
                    ("character", o.Character, n.Character), ("listener", o.AudioListener, n.AudioListener), ("sound", o.AudioSource, n.AudioSource) })
                    Same(a, b, o.Name + ": " + what);
                Assert.AreEqual(o.Body?.Kind, n.Body?.Kind, o.Name + ": body");
                Assert.AreEqual(o.Parent, n.Parent, o.Name + ": parent");
                Assert.AreEqual(o.Script, n.Script, o.Name + ": script");
                if (o.Mesh == null) continue;
                Assert.AreEqual(Spread(o.Mesh.Colors), Spread(n.Mesh.Colors), 0.02f, o.Name + ": colours");
                Assert.AreEqual(Spread(o.Mesh.MoreUvs), Spread(n.Mesh.MoreUvs), 1e-3f, o.Name + ": UVs");
                Assert.AreEqual(o.Mesh.PerVertex, n.Mesh.PerVertex, o.Name + ": bones of a point");
            }
            foreach (var m in was.Materials)
            {
                var n = now.Materials.Find(x => x.Id == m.Id);
                Assert.AreEqual(m.Surface, n.Surface, m.Name);
                Assert.AreEqual(m.Opacity, n.Opacity, 1e-3f, m.Name);
                Assert.AreEqual(m.UsesVertexColors, n.UsesVertexColors, m.Name);
                if (m.Surface == "mask") Assert.AreEqual(m.Cutoff, n.Cutoff, 1e-3f, m.Name);
            }
            Assert.AreEqual(now.Write(), scene.Read().Write(), "reading it again gives the same");
        }

        static (float, float) Ends(float[] list) => list.Length == 0 ? (0, 0) : (list.Min(), list.Max());
        static float Spread(float[] list) => Ends(list).Item2 - Ends(list).Item1;

        static void Same(object a, object b, string what)
        {
            if (a is Map m)
            {
                Assert.IsTrue(b is Map, what + " is there");
                foreach (var pair in m) Same(pair.Value, Parts.Get((Map)b, pair.Key), what + "." + pair.Key);
            }
            else if (a is List<object> list)
                for (var i = 0; i < list.Count; i++) Same(list[i], b is float[] floats ? floats[i] : ((List<object>)b)[i], what);
            else if (a is long || a is double || a is float) Assert.AreEqual(Convert.ToSingle(a), Convert.ToSingle(b), 1e-3f, what);
            else Assert.AreEqual(a, b, what);
        }

        [Test]
        public void WhatUnityCannotMakeIsKept()
        {
            Written(Level());
            Assert.IsFalse(Root("Jelly").TryGetComponent<Cloth>(out _), "no cloth for what has a volume");
            Assert.IsTrue(Root("Flag").TryGetComponent<Cloth>(out var cloth), "but for a sheet");
            Assert.AreEqual(4, cloth.coefficients.Count(c => c.maxDistance == 0), "four corners are held");
        }

        [Test]
        public void EditsInUnityAreSeen()
        {
            var scene = Written(Level());
            Root("Walker").GetComponents<CharacterController>()[0].height = 1.5f;
            Object.DestroyImmediate(Root("Weight").GetComponents<Joint>()[0]);
            Root("Door").GetComponents<AetherScript>()[0].code = "fn update(dt) {}";
            var now = scene.Read();
            var walker = now.Objects.Find(o => o.Id == "walker").Character;
            Assert.AreEqual(1.5f, Parts.Number(walker, "height", 0), 1e-3f);
            Assert.AreEqual(12f, Parts.Number(walker, "push_mass", 0), 1e-3f, "what Unity does not have stays");
            Assert.IsNull(now.Objects.Find(o => o.Id == "weight").Joint, "a deleted joint is gone");
            Assert.AreEqual("fn update(dt) {}", Parts.Text(now.Scripts.Single().Source, "code"));
        }

        [Test]
        public void UndoTakesBackOneStep()
        {
            Written(Level());
            Assert.IsNotNull(Root("Door"));
            Undo.PerformUndo();
            Assert.IsNull(Root("Door"), "all of it is gone at once");
            Undo.PerformRedo();
            Assert.IsNotNull(Root("Door"), "and comes back");
        }

        [Test]
        public void AThingThatStopsMovingLosesItsJointOnlyHere()
        {
            var scene = Written(Level());
            var news = new Package { App = "Aether" };
            var door = Level().Objects.Find(o => o.Id == "door");
            (door.Body, door.Fields, door.Mesh, door.IsSameMesh) = (new Body { Kind = "static", Collider = "box" }, new List<string> { "body" }, null, true);
            news.Objects.Add(door);
            scene.Write(news);
            Assert.IsFalse(Root("Door").TryGetComponent<Rigidbody>(out _), "it has no moving body");
            Assert.IsNotNull(scene.Read().Objects.Find(o => o.Id == "door").Joint, "Aether's joint is not deleted");
        }
    }
}
