// Plays Unity without Unity: the engine-free part of the package with a scene that is only a
// list. `crates/aether_agent/tests/unity_core.rs` compiles and drives it, one line of JSON at a
// time.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using Aether.Core;

using Map = System.Collections.Generic.Dictionary<string, object>;

class FakeScene : IScene
{
    public string App => "Unity 6000.3.1f1";
    public string FileId => "level-1";
    public Package Now = new Package { Format = Package.OwnFormat };
    public int Writes;

    public Package Read()
    {
        // A copy, since packages are turned around on the way.
        var copy = Package.Read(Now.Write());
        (copy.App, copy.FileId, copy.FileName) = (App, FileId, "Level");
        copy.Present = copy.Objects.Select(o => o.Id).Concat(copy.Materials.Select(m => m.Id))
            .Concat(copy.Rigs.Select(r => r.Id)).Concat(copy.Collections.Select(c => c.Id)).ToList();
        return copy;
    }

    static void Put<T>(List<T> list, T item, Func<T, string> id)
    {
        list.RemoveAll(x => id(x) == id(item));
        list.Add(item);
    }

    public List<string> Write(Package news)
    {
        Writes++;
        var images = Now.Images.Count;
        Now.Images.AddRange(news.Images);
        foreach (var m in news.Materials)
        {
            foreach (var kind in m.Textures.Keys.ToList()) m.Textures[kind] += images;
            Put(Now.Materials, m, x => x.Id);
        }
        foreach (var c in news.Collections) Put(Now.Collections, c, x => x.Id);
        foreach (var r in news.Rigs)
        {
            var old = Now.Rigs.Find(x => x.Id == r.Id);
            if (old != null) r.Clips.AddRange(old.Clips.Where(c => r.Clips.All(n => n.Name != c.Name)));
            Put(Now.Rigs, r, x => x.Id);
        }
        var (sounds, scripts) = (Now.Sounds.Count, Now.Scripts.Count);
        Now.Sounds.AddRange(news.Sounds);
        Now.Scripts.AddRange(news.Scripts);
        foreach (var o in news.Objects)
        {
            var old = Now.Objects.Find(x => x.Id == o.Id);
            // Large things only come if they are new.
            if (o.Script != null) o.Script += scripts;
            if (Package.Sound(o.AudioSource) is int number)
            {
                var key = Parts.Text(Parts.Inner(o.AudioSource, "sound"), "type") == "file" ? "sound" : "rendered";
                o.AudioSource = Parts.With(o.AudioSource, ("sound",
                    Parts.With(Parts.Inner(o.AudioSource, "sound"), (key, number + sounds))));
            }
            if (old != null && !o.Has("script")) o.Script = old.Script;
            if (old != null && !o.Has("audio_source")) o.AudioSource = old.AudioSource;
            // As Unity does it: polygons become triangles.
            if (o.Mesh != null)
            {
                var (joints, toRig) = (o.Mesh.Joints, o.Mesh.ToRig);
                o.Mesh = Geometry.ToPolygons(Geometry.ToTriangles(o.Mesh));
                (o.Mesh.Joints, o.Mesh.ToRig) = (joints, toRig);
            }
            else if (o.IsSameMesh && old != null) o.Mesh = old.Mesh;
            o.IsSameMesh = false;
            Put(Now.Objects, o, x => x.Id);
        }
        Now.Objects.RemoveAll(o => news.Removed.Contains(o.Id));
        return new List<string>();
    }
}

static class Program
{
    static void Is(bool isSo, string what)
    {
        if (!isSo) throw new Exception("not so: " + what);
    }

    static bool Near(IEnumerable<float> a, IEnumerable<float> b, float most = 1e-4f) =>
        a.Count() == b.Count() && a.Zip(b, (x, y) => Math.Abs(x - y)).All(d => d <= most);

    static void Refuses(Action what, string name)
    {
        try { what(); }
        catch (AetherException) { return; }
        throw new Exception("accepted: " + name);
    }

    // Two squares at a right angle that share the edge from (0,0,0) to (0,1,0), in Unity's axes.
    static Shape Corner() => new Shape
    {
        Positions = new float[] { 0, 0, 0, 0, 1, 0, 1, 1, 0, 1, 0, 0, 0, 1, 1, 0, 0, 1 },
        FaceSizes = new uint[] { 4, 4 }, FaceVerts = new uint[] { 0, 1, 2, 3, 0, 5, 4, 1 },
        FaceFlags = new uint[] { 8, 8 },
    };

    static void Units()
    {
        // JSON.
        var text = "{\"a\":[1,-2.5,\"\\u00e9\\n\\\"\\\\\",true,null,9007199254740993]}";
        var list = (List<object>)((Map)Json.Read(text))["a"];
        Is((string)list[2] == "\u00e9\n\"\\" && (long)list[5] == 9007199254740993, "values stay exact");
        Is(Json.Write(Json.Read(Json.Write(Json.Read(text)))) == Json.Write(Json.Read(text)), "the same again");
        foreach (var bad in new[] { "", "{", "[1,]", "{\"a\" 1}", "\"\\x\"", "1 2", "tru", new string('[', 5000) })
            Refuses(() => Json.Read(bad), bad.Length > 20 ? "deep" : bad);
        Refuses(() => Json.Write(float.NaN), "NaN");
        foreach (var bad in new[] { "{\"format\":3}", "{\"format\":7}", "[]", "{\"format\":5,\"objects\":[{\"id\":5}]}",
            "{\"format\":5,\"objects\":[{\"id\":\"a\",\"mesh\":{\"data\":{\"positions\":[0,0,0],"
                + "\"face_sizes\":[3],\"face_verts\":[0,1,2]}}}]}",
            "{\"format\":6,\"objects\":[{\"id\":\"a\",\"script\":0}]}", "{\"format\":6,\"objects\":[{\"id\":\"a\",\"joint\":3}]}" })
            Refuses(() => Package.Read(bad), bad);

        // Axes: looking along -Z becomes looking along +Z, and twice is nothing.
        var place = new Place { Translation = new float[] { 1, 2, 3 }, Rotation = new[] { 0.1f, 0.2f, 0.3f, 0.9f } };
        Axes.Mirror(place);
        Is(Near(place.Translation, new float[] { 1, 2, -3 }), "Z");
        Is(Near(place.Rotation, new[] { -0.1f, -0.2f, 0.3f, 0.9f }), "turns");
        Is(Math.Abs(Colors.ToLinear(Colors.ToGamma(0.3f)) - 0.3f) < 1e-5, "colours");

        // Polygons: smooth across the edge, and not if it is sharp.
        var soft = Geometry.ToTriangles(Corner());
        Is(soft.Positions.Length == 18 && soft.Slots[0].Length == 12, "6 points, 4 triangles");
        var half = (float)Math.Sqrt(0.5);
        Is(Near(soft.Normals.Take(3), new[] { -half, 0, -half }), "a normal between both");
        var hard = Corner();
        (hard.Edges, hard.EdgeFlags) = (new uint[] { 0, 1 }, new uint[] { 4 });
        var sharp = Geometry.ToTriangles(hard);
        Is(sharp.Positions.Length == 24, "8 points");
        Is(Near(sharp.Normals.Take(3), new float[] { 0, 0, -1 }), "front faces look at -Z");
        var back = Geometry.ToPolygons(sharp);
        var ends = back.Edges.SelectMany(v => back.Positions.Skip(3 * (int)v).Take(3)).OrderBy(x => x);
        Is(back.Positions.Length == 18 && ends.SequenceEqual(new float[] { 0, 0, 0, 0, 0, 1 }), "the edge is found again");
        var again = Geometry.ToTriangles(back);
        Is(Near(again.Normals.Take(3), new float[] { 0, 0, -1 }), "and looks the same");
        // An L is cut without covering its hollow.
        var l = new Shape
        {
            Positions = new float[] { 0, 0, 0, 0, 2, 0, 1, 2, 0, 1, 1, 0, 2, 1, 0, 2, 0, 0 },
            FaceSizes = new uint[] { 6 }, FaceVerts = new uint[] { 0, 1, 2, 3, 4, 5 },
        };
        for (var turn = 0; turn < 6; turn++)
        {
            l.FaceVerts = l.FaceVerts.Skip(1).Concat(l.FaceVerts.Take(1)).ToArray();
            Is(Math.Abs(Area(Geometry.ToTriangles(l)) - 3) < 1e-5, "its area is 3");
        }

        // Weights add up, the strongest first.
        var tied = new TriangleMesh
        {
            Positions = new float[] { 0, 0, 0, 1, 0, 0, 0, 1, 0 }, Bones = new[] { 0, 1, 2, 0, 1, 0, 0, 0, 2, 0, 0, 0 },
            Weights = new[] { 0.2f, 0.5f, 0.3f, 0, 1, 0, 0, 0, 0.33f, 0, 0, 0 },
        };
        tied.Slots.Add(new[] { 0, 1, 2 });
        var ties = Geometry.ToPolygons(tied);
        for (var p = 0; p < 3; p++)
            Is(ties.Weights.Skip(4 * p).Take(4).Sum(w => w) == 65535, "weights add up");
        Is(ties.Bones.Take(3).SequenceEqual(new uint[] { 1, 2, 0 }), "the strongest first");

        // Colours and further UVs split and stay, as do eight bones.
        var painted = Corner();
        painted.Colors = Enumerable.Range(0, 32).Select(i => i < 16 ? 1f : i / 32f).ToArray();
        painted.Uvs = new float[16];
        painted.Uvs[3] = 1;
        painted.MoreUvs = Enumerable.Range(0, 32).Select(i => i / 32f).ToArray();
        painted.Joints = Enumerable.Range(0, 8).Select(i => "bone" + i).ToList();
        (painted.HasTies, painted.PerVertex) = (true, 8);
        painted.Bones = Enumerable.Range(0, 48).Select(i => (uint)i % 8).ToArray();
        painted.Weights = Enumerable.Range(0, 48).Select(i => i % 8 == 0 ? 65535u - 7 * 8000 : 8000u).ToArray();
        painted.Check();
        var layers = Geometry.ToTriangles(painted);
        Is(layers.Colors.Length == 32 && layers.MoreUvs.Length == 32 && layers.Bones.Length == 64, "one vertex for each corner");
        var kept = Geometry.ToPolygons(layers);
        Is(kept.Positions.Length == 18 && kept.PerVertex == 8 && kept.Weights.Take(8).Sum(w => w) == 65535, "eight bones");
        string Look(Shape s, int corner) => s.FaceVerts[corner] + ":" + string.Join(" ", s.Colors.Skip(4 * corner).Take(4)
            .Concat(s.Uvs.Skip(2 * corner).Take(2)).Concat(s.MoreUvs.Skip(2 * corner).Take(2))
            .Concat(s.MoreUvs.Skip(2 * (s.FaceVerts.Length + corner)).Take(2)));
        string Seen(Shape s) => string.Join("|", Enumerable.Range(0, s.FaceVerts.Length).Select(c =>
            string.Join(" ", s.Positions.Skip(3 * (int)s.FaceVerts[c]).Take(3)) + Look(s, c).Split(':')[1]).Distinct().OrderBy(x => x, StringComparer.Ordinal));
        Is(Seen(kept) == Seen(painted), "each corner keeps its values");
        var mirrored = painted.Copy();
        Axes.Mirror(mirrored);
        Is(Look(mirrored, 1) == Look(painted, 3) && Look(mirrored, 0) == Look(painted, 0), "they turn with the corners");
        Axes.Mirror(mirrored);
        Is(mirrored.Colors.SequenceEqual(painted.Colors) && mirrored.MoreUvs.SequenceEqual(painted.MoreUvs), "and back");
        var written = new Package();
        written.Objects.Add(new Thing { Id = "a", Mesh = painted });
        written.Materials.Add(new Material { Id = "m", Surface = "mask", Cutoff = 0.25f, Opacity = 0.5f, UsesVertexColors = true });
        var read = Package.Read(written.Write());
        Is(Seen(read.Objects[0].Mesh) == Seen(painted) && read.Objects[0].Mesh.PerVertex == 8, "written and read");
        Is((read.Materials[0].Surface, read.Materials[0].Cutoff, read.Materials[0].Opacity) == ("mask", 0.25f, 0.5f), "holes");
        painted.PerVertex = 5;
        Refuses(() => painted.Check(), "five bones");

        // Parts of the game.
        var hinge = (Map)Json.Read("{\"kind\":{\"type\":\"revolute\",\"axis\":[1,2,3]},\"anchor\":[1,2,3],\"compliance\":0.5}");
        var door = new Thing { Joint = hinge };
        Parts.Mirror(door);
        Is(Parts.Vector(Parts.Inner(door.Joint, "kind"), "axis", 0, 0, 0).SequenceEqual(new float[] { -1, -2, 3 }), "the axis of a hinge");
        Is(Parts.Vector(door.Joint, "anchor", 0, 0, 0).SequenceEqual(new float[] { 1, 2, -3 }), "its place");
        Is(Parts.Number(door.Joint, "compliance", 0) == 0.5f && Parts.Vector(hinge, "anchor", 0, 0, 0)[2] == 3, "the rest stays");
        foreach (var give in new[] { 0, 0.001f, 0.01f, 0.5f })
            Is(Math.Abs(Parts.Compliance(Parts.Stiffness(give)) - give) < 1e-3, "how cloth gives way");
        var sheet = new float[] { 0, 0, 0, 2, 0, 0, 2, 1, 0, 0, 1, 0, 1, 0.5f, 0 };
        var corners = (Map)Json.Read("{\"type\":\"corners\"}");
        Is(Parts.Pinned(sheet, new float[] { 1, 1, 1 }, corners).SetEquals(new[] { 0, 1, 2, 3 }), "the corners of a sheet");
        var top = (Map)Json.Read("{\"type\":\"side\",\"direction\":[0,5,0]}");
        Is(Parts.Pinned(sheet, new float[] { 1, 1, 1 }, top).SetEquals(new[] { 2, 3 }), "its upper side");
        Is(Parts.Pinned(sheet, new float[] { 1, 1, 1 }, null).Count == 0, "or nothing");
        var tent = new Shape { FaceSizes = new uint[] { 3, 3, 3, 3 }, FaceVerts = new uint[] { 0, 1, 2, 0, 3, 1, 1, 3, 2, 2, 3, 0 } };
        Is(Parts.IsClosed(tent) && !Parts.IsClosed(Corner()), "what has a volume");
        Is(Sound.Kind(new byte[] { 82, 73, 70, 70, 0, 0, 0, 0, 87, 65, 86, 69 }) == "wav" && Sound.Kind(new byte[] { 1 }) == null, "sounds");

        // Masks.
        var pixels = new byte[] { 0, 200, 100, 255, 0, 0, 255, 255 };
        var mask = Colors.ToMask(pixels, null, 1, 1);
        Is(mask[0] == 100 && mask[3] == 55 && mask[4] == 255 && mask[7] == 255, "metal and smoothness");
        var same = Colors.FromMask(mask, 1, 1);
        Is(same[1] == 200 && same[2] == 100, "and back");

        // Movement.
        var turned = new Channel
        {
            Property = "rotation", Times = new float[] { 0, 1 }, Values = new float[] { 0, 0, 0, 1, 0, -half, 0, -half },
        };
        var curves = Motion.ToCurves(turned);
        Is(curves.Length == 4 && curves[3][1].Value > 0 && curves[1][0].Out > 0, "the short way around");
        var step = Motion.ToCurves(new Channel { Property = "weight", Curve = "step", Times = new float[] { 0 }, Values = new float[] { 1 } });
        Is(float.IsInfinity(step[0][0].Out), "steps");
        var bent = Motion.FromCurves("a", "translation", (n, t) => n == 0 ? t * t : n, new float[] { 0, 1 }, 30, false);
        Is(bent.Times.Length > 5 && bent.Times.Last() == 1 && bent.Values.Length == 3 * bent.Times.Length, "bent ones get keys");
        var straight = Motion.FromCurves("a", "translation", (n, t) => t * n, new float[] { 0, 1, 2 }, 30, false);
        Is(straight.Times.SequenceEqual(new float[] { 0, 2 }), "straight ones do not");
        var still = Motion.FromCurves("a", "scale", (n, t) => 1, new float[] { 0, 2 }, 30, false);
        Is(still.Times.Length == 1, "nor do still ones");
        Refuses(() => Motion.ToCurves(new Channel { Property = "scale", Times = new float[] { 0 }, Values = new float[] { 1 } }), "too few values");
    }

    static double Area(TriangleMesh m)
    {
        double sum = 0;
        foreach (var t in m.Slots)
            for (var i = 0; i < t.Length; i += 3)
            {
                double[] P(int v) => Enumerable.Range(3 * v, 3).Select(n => (double)m.Positions[n]).ToArray();
                double[] a = P(t[i]), b = P(t[i + 1]), c = P(t[i + 2]);
                double[] u = a.Zip(b, (x, y) => y - x).ToArray(), v_ = a.Zip(c, (x, y) => y - x).ToArray();
                double x0 = u[1] * v_[2] - u[2] * v_[1], x1 = u[2] * v_[0] - u[0] * v_[2], x2 = u[0] * v_[1] - u[1] * v_[0];
                sum += Math.Sqrt(x0 * x0 + x1 * x1 + x2 * x2) / 2;
            }
        return sum;
    }

    static void Main(string[] arguments)
    {
        if (arguments.Length == 0)
        {
            Units();
            Console.WriteLine("{\"ok\":true}");
            return;
        }
        var scene = new FakeScene();
        var link = new Link(scene, new Client(arguments[0]));
        var clock = Stopwatch.StartNew();
        void Run(Func<bool> isDone)
        {
            var start = clock.Elapsed.TotalSeconds;
            while (!isDone())
            {
                link.Tick(clock.Elapsed.TotalSeconds);
                Is(clock.Elapsed.TotalSeconds - start < 20, "it ends in time");
                System.Threading.Thread.Sleep(2);
            }
        }
        string line;
        while ((line = Console.ReadLine()) != null)
        {
            var ask = (Map)Json.Read(line);
            string Text(string key) => ask.TryGetValue(key, out var v) ? (string)v : null;
            var o = Text("id") == null ? null : scene.Now.Objects.Find(x => x.Id == Text("id") || x.Name == Text("id"));
            switch (Text("do"))
            {
                case "open":
                    // In Aether's axes, as if somebody had built it here.
                    scene.Now = Package.Read(File.ReadAllText(Text("file")));
                    Axes.Mirror(scene.Now);
                    break;
                case "send": link.Send(); Run(() => !link.IsBusy); break;
                case "fetch": link.Fetch(Text("wanted")); Run(() => !link.IsBusy); break;
                case "resolve": link.Resolve(null, Text("keep") == "aether"); Run(() => !link.IsBusy); break;
                case "live": link.SetLive(true); break;
                case "wait":
                    var until = clock.Elapsed.TotalSeconds + (long)ask["ms"] / 1000.0;
                    Run(() => clock.Elapsed.TotalSeconds > until && !link.IsBusy);
                    break;
                case "move":
                    o.Place.Translation = new[] { (float)(long)ask["x"], 0, 5 };
                    link.Edited(clock.Elapsed.TotalSeconds);
                    break;
                case "mass": o.Body = new Body { Mass = (long)ask["kg"] }; link.Edited(clock.Elapsed.TotalSeconds); break;
                // Unity hands on what it was given, with other values where it has some.
                case "anchor":
                    o.Joint = Parts.With(o.Joint, ("anchor", new float[] { 0, (float)(long)ask["y"], 1 }));
                    link.Edited(clock.Elapsed.TotalSeconds);
                    break;
                case "script":
                    scene.Now.Scripts.Add(new Script { Name = "Here", Source = new Map { ["type"] = "code", ["code"] = Text("code") } });
                    o.Script = scene.Now.Scripts.Count - 1;
                    link.Edited(clock.Elapsed.TotalSeconds);
                    break;
                case "delete": scene.Now.Objects.Remove(o); link.Edited(clock.Elapsed.TotalSeconds); break;
            }
            Console.WriteLine(Json.Write(new Map
            {
                ["message"] = link.Message, ["error"] = link.IsError, ["writes"] = scene.Writes,
                ["conflicts"] = link.Conflicts.Select(c => c.Field),
                ["objects"] = scene.Now.Objects.ToDictionary(x => x.Name, x => (object)new Map
                {
                    ["at"] = x.Place.Translation, ["mass"] = x.Body?.Mass,
                    ["faces"] = x.Mesh?.FaceSizes.Length, ["bones"] = x.Mesh?.Joints.Count,
                    ["joint"] = x.Joint, ["soft"] = x.SoftBody != null, ["character"] = x.Character != null,
                    ["sound"] = Package.Sound(x.AudioSource) is int n ? scene.Now.Sounds[n].Name : null,
                    ["script"] = x.Script is int s ? scene.Now.Scripts[s].Name : null,
                    ["colors"] = x.Mesh?.Colors.Length, ["uvs"] = x.Mesh?.MoreUvs.Length,
                }),
                ["surfaces"] = scene.Now.Materials.Select(m => m.Surface),
                ["clips"] = scene.Now.Rigs.Sum(r => r.Clips.Count),
            }));
        }
    }
}
