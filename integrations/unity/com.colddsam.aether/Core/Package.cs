using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;

namespace Aether.Core
{
    using Map = Dictionary<string, object>;

    /// <summary>Position, rotation as x, y, z, w, and scale.</summary>
    public class Place
    {
        public float[] Translation = { 0, 0, 0 };
        public float[] Rotation = { 0, 0, 0, 1 };
        public float[] Scale = { 1, 1, 1 };
    }

    public class Collection
    {
        public string Id = "", Name = "", Parent;
        public List<string> Fields = new List<string>();
    }

    public class Image
    {
        public string Name = "";
        /// <summary>A PNG or JPEG file.</summary>
        public byte[] Data;
    }

    /// <summary>Colours are linear.</summary>
    public class Material
    {
        public string Id = "", Name = "";
        public float[] BaseColor = { 0.8f, 0.8f, 0.8f };
        public float Metallic, Roughness = 0.5f;
        public float[] Emissive = { 0, 0, 0 };
        public float EmissiveStrength = 1, NormalScale = 1;
        /// <summary>Numbers of images by what they are for.</summary>
        public SortedDictionary<string, int> Textures = new SortedDictionary<string, int>();
        public float Opacity = 1, Cutoff = 0.5f;
        /// <summary>opaque, mask or blend.</summary>
        public string Surface = "opaque";
        /// <summary>The colours of the mesh are multiplied with the base colour.</summary>
        public bool UsesVertexColors;
        /// <summary>Textures that lie on the second set of UVs.</summary>
        public List<string> SecondUvs = new List<string>();
        public List<string> Fields = new List<string>();
    }

    public class Bone
    {
        public string Name = "";
        public int? Parent;
        public Place Rest = new Place();
    }

    public class Channel
    {
        public string Target = "";
        /// <summary>Such as translation, rotation, scale, weight or light_intensity.</summary>
        public string Property = "";
        /// <summary>step, linear or cubic.</summary>
        public string Curve = "linear";
        public float[] Times = { }, Values = { };
    }

    public class Clip
    {
        public string Name = "";
        public List<Channel> Channels = new List<Channel>();
    }

    public class Skeleton
    {
        public string Id = "", Object = "", Active;
        public List<Bone> Bones = new List<Bone>();
        public List<Clip> Clips = new List<Clip>();
        public List<string> Fields = new List<string>();
    }

    public class ShapeKey
    {
        public string Name = "";
        public float Rest;
        public uint[] Verts = { };
        public float[] Shifts = { };
    }

    /// <summary>A mesh of polygons.</summary>
    public class Shape
    {
        public float[] Positions = { };
        public uint[] FaceSizes = { }, FaceVerts = { };
        public float[] Uvs = { };
        /// <summary>Up to three further sets, one whole set after the other.</summary>
        public float[] MoreUvs = { };
        /// <summary>Linear red, green, blue and alpha of each corner.</summary>
        public float[] Colors = { };
        /// <summary>Pairs of vertices, and for each whether it is a seam (2) or sharp (4).</summary>
        public uint[] Edges = { }, EdgeFlags = { };
        /// <summary>8 for smooth faces.</summary>
        public uint[] FaceFlags = { };
        /// <summary>Material of each face.</summary>
        public uint[] Slots = { };
        /// <summary>`PerVertex` for each vertex. The weights of a vertex add up to 65535.</summary>
        public uint[] Bones = { }, Weights = { };
        /// <summary>4, or 8 if more than four bones move some vertex.</summary>
        public int PerVertex = 4;
        public bool HasTies;
        public List<string> Joints = new List<string>();
        public List<ShapeKey> Shapes = new List<ShapeKey>();
        /// <summary>The way from the mesh to the skeleton: three columns and a translation.</summary>
        public float[] ToRig;
        public bool IsResult;

        /// <summary>One whose lists can be changed without changing this one.</summary>
        public Shape Copy()
        {
            var s = (Shape)MemberwiseClone();
            (s.Positions, s.Uvs) = ((float[])Positions.Clone(), (float[])Uvs.Clone());
            (s.MoreUvs, s.Colors) = ((float[])MoreUvs.Clone(), (float[])Colors.Clone());
            (s.FaceVerts, s.ToRig) = ((uint[])FaceVerts.Clone(), (float[])ToRig?.Clone());
            s.Joints = new List<string>(Joints);
            s.Shapes = Shapes.Select(k => new ShapeKey
                { Name = k.Name, Rest = k.Rest, Verts = k.Verts, Shifts = (float[])k.Shifts.Clone() }).ToList();
            return s;
        }
    }

    public class Light
    {
        /// <summary>directional, point, spot or area.</summary>
        public string Kind = "point";
        public float Range = 10, Angle = 45, Blend, Width = 1, Height = 1;
        public bool IsRound;
        public float[] Color = { 1, 1, 1 };
        public float Intensity = 20, Radius;
        public bool CastsShadow = true;
    }

    public class Camera
    {
        public float Angle = 50, Near = 0.1f;
        public float? Far, OrthoHeight;
    }

    public class Body
    {
        /// <summary>static, dynamic or kinematic.</summary>
        public string Kind = "dynamic";
        /// <summary>auto, sphere, box, capsule, convex_hull, decomposed or mesh.</summary>
        public string Collider = "auto";
        public float[] HalfSize = { 0.5f, 0.5f, 0.5f };
        public float Radius = 0.5f, HalfHeight = 0.5f;
        public int MaxPieces = 16;
        public float? Mass;
        public float Friction = 0.5f, StaticFriction = 0.6f, Restitution;
        public float LinearDamping = 0.02f, AngularDamping = 0.05f, GravityScale = 1;
        public bool IsSensor;
    }

    public class Thing
    {
        public string Id = "", Name = "", Parent, BoneName, Rig;
        public Place Place = new Place();
        public bool IsVisible = true, IsSameMesh;
        public List<string> Collections = new List<string>(), Materials = new List<string>();
        public Shape Mesh;
        public Light Light;
        public Camera Camera;
        public Body Body;
        /// <summary>As Aether writes them. <see cref="Parts"/> reads them.</summary>
        public Map Joint, SoftBody, Character, AudioSource, AudioListener;
        /// <summary>Its place among the scripts of the package. In news, this and the sound are
        /// only there if they are new.</summary>
        public int? Script;
        /// <summary>Only ever comes from programs that drive things, and goes back as it was.</summary>
        public object Driven;
        public List<string> Fields = new List<string>();

        public bool Has(string field) => Fields.Count == 0 || Fields.Contains(field);
    }

    /// <summary>What Aether and a connector hand each other. Right-handed, Y up, in metres.</summary>
    public class Package
    {
        public const int OwnFormat = 6;
        const int OldestFormat = 4;

        public int Format = OwnFormat;
        public string App = "", FileId = "", FileName = "", FilePath = "";
        public List<Collection> Collections = new List<Collection>();
        public List<Image> Images = new List<Image>();
        public List<Sound> Sounds = new List<Sound>();
        public List<Script> Scripts = new List<Script>();
        public List<Material> Materials = new List<Material>();
        public List<Skeleton> Rigs = new List<Skeleton>();
        public List<Thing> Objects = new List<Thing>();
        public List<string> Present;
        public List<string> Removed = new List<string>();
        /// <summary>Goes back to Aether exactly as it came.</summary>
        public Map Receipts = new Map();
        public List<string> Warnings = new List<string>();
        public Dictionary<string, string> Choices = new Dictionary<string, string>();
        /// <summary>shared, selection or all.</summary>
        public string Wanted = "shared";

        public static Package Read(string text) => Read(Json.Read(text));

        public static Package Read(object json)
        {
            try
            {
                return ReadAll(json as Map ?? throw new InvalidCastException());
            }
            catch (Exception e) when (e is InvalidCastException || e is FormatException
                || e is NullReferenceException || e is OverflowException)
            {
                throw new AetherException("The package is damaged.");
            }
        }

        static Package ReadAll(Map m)
        {
            var p = new Package { Format = (int)Whole(m, "format", 0) };
            if (p.Format > OwnFormat || p.Format < OldestFormat)
                throw new AetherException("The package has format " + p.Format + ", but this connector "
                    + "knows " + OldestFormat + " to " + OwnFormat + ". Use the same version of both.");
            p.App = Text(m, "app");
            var file = Get(m, "file") as Map ?? new Map();
            (p.FileId, p.FileName, p.FilePath) = (Text(file, "id"), Text(file, "name"), Text(file, "path"));
            p.Collections = Each(m, "collections", c => new Collection
            {
                Id = Text(c, "id"), Name = Text(c, "name"), Parent = (string)Get(c, "parent"),
                Fields = Texts(c, "fields"),
            });
            p.Images = Each(m, "images", i => new Image
            {
                Name = Text(i, "name"), Data = Convert.FromBase64String((string)i["file"]),
            });
            p.Sounds = Each(m, "sounds", s => new Sound
            {
                Name = Text(s, "name"), Data = Convert.FromBase64String((string)s["file"]),
            });
            p.Scripts = Each(m, "scripts", s => new Script { Name = Text(s, "name"), Source = (Map)s["source"] });
            p.Materials = Each(m, "materials", ReadMaterial);
            p.Rigs = Each(m, "rigs", r => new Skeleton
            {
                Id = Text(r, "id"), Object = Text(r, "object"), Active = (string)Get(r, "active"),
                Bones = Each(r, "bones", b => new Bone
                {
                    Name = Text(b, "name"), Rest = ReadPlace(Get(b, "rest")),
                    Parent = Get(b, "parent") == null ? (int?)null : (int)Whole(b, "parent", 0),
                }),
                Clips = Each(r, "clips", c => new Clip
                {
                    Name = Text(c, "name"),
                    Channels = Each(c, "channels", h => new Channel
                    {
                        Target = Text(h, "target"), Property = Text(h, "property"), Curve = Text(h, "curve"),
                        Times = Floats(h, "times"), Values = Floats(h, "values"),
                    }),
                }),
                Fields = Texts(r, "fields"),
            });
            p.Objects = Each(m, "objects", ReadThing);
            foreach (var o in p.Objects)
                if (o.Script is int script && (script < 0 || script >= p.Scripts.Count)
                    || Sound(o.AudioSource) is int sound && (sound < 0 || sound >= p.Sounds.Count)) throw new FormatException();
            p.Present = Get(m, "present") == null ? null : Texts(m, "present");
            p.Removed = Texts(m, "removed");
            p.Receipts = Get(m, "receipts") as Map ?? new Map();
            p.Warnings = Texts(m, "warnings");
            return p;
        }

        /// <summary>The place of the file that something plays. Synthesized sounds may come with one.
        /// </summary>
        public static int? Sound(Map source)
        {
            var sound = Parts.Inner(source, "sound");
            return (int?)Parts.Maybe(sound, Parts.Text(sound, "type") == "file" ? "sound" : "rendered");
        }

        static Material ReadMaterial(Map m)
        {
            var out_ = new Material { Id = Text(m, "id"), Name = Text(m, "name"), Fields = Texts(m, "fields") };
            out_.BaseColor = Floats(m, "base_color", out_.BaseColor);
            out_.Metallic = Number(m, "metallic", 0);
            out_.Roughness = Number(m, "roughness", 0.5f);
            out_.Emissive = Floats(m, "emissive", out_.Emissive);
            out_.EmissiveStrength = Number(m, "emissive_strength", 1);
            out_.NormalScale = Number(m, "normal_scale", 1);
            foreach (var pair in Get(m, "textures") as Map ?? new Map())
                out_.Textures[pair.Key] = Convert.ToInt32(pair.Value, CultureInfo.InvariantCulture);
            out_.Opacity = Number(m, "opacity", 1);
            if (Get(m, "surface") is Map surface)
                (out_.Surface, out_.Cutoff) = (Text(surface, "type"), Number(surface, "cutoff", 0.5f));
            out_.UsesVertexColors = Flag(m, "vertex_colors", false);
            out_.SecondUvs = Texts(m, "second_uvs");
            return out_;
        }

        static Thing ReadThing(Map m)
        {
            var o = new Thing
            {
                Id = Text(m, "id"), Name = Text(m, "name"), Parent = (string)Get(m, "parent"),
                BoneName = (string)Get(m, "bone"), Place = ReadPlace(Get(m, "transform")),
                IsVisible = Flag(m, "visible", true), IsSameMesh = Flag(m, "same_mesh", false),
                Collections = Texts(m, "collections"), Materials = Texts(m, "materials"),
                Rig = (string)Get(m, "rig"), Driven = Get(m, "driven"), Fields = Texts(m, "fields"),
            };
            if (Get(m, "mesh") is Map mesh) o.Mesh = ReadShape(mesh);
            if (Get(m, "light") is Map light)
            {
                var values = (Map)light["kind"];
                o.Light = new Light
                {
                    Kind = Text(values, "type"), Range = Number(values, "range", 10), Angle = Number(values, "angle_degrees", 45),
                    Blend = Number(values, "blend", 0), Width = Number(values, "width", 1),
                    Height = Number(values, "height", 1), IsRound = Flag(values, "round", false),
                    Color = Floats(light, "color"), Intensity = Number(light, "intensity", 20),
                    CastsShadow = Flag(light, "casts_shadow", true), Radius = Number(light, "radius", 0),
                };
            }
            if (Get(m, "camera") is Map camera)
                o.Camera = new Camera
                {
                    Angle = Number(camera, "fov_y_degrees", 50), Near = Number(camera, "near", 0.1f),
                    Far = Maybe(camera, "far"), OrthoHeight = Maybe(camera, "ortho_height"),
                };
            if (Get(m, "body") is Map body)
            {
                var b = o.Body = new Body { Kind = Text(body, "kind") };
                if (b.Kind == "") b.Kind = "dynamic";
                var collider = Get(body, "collider") as Map ?? new Map { ["type"] = "auto" };
                b.Collider = Text(collider, "type");
                b.HalfSize = Floats(collider, "half_size", b.HalfSize);
                b.Radius = Number(collider, "radius", b.Radius);
                b.HalfHeight = Number(collider, "half_height", b.HalfHeight);
                b.MaxPieces = (int)Whole(collider, "max_pieces", 16);
                b.Mass = Maybe(body, "mass");
                b.Friction = Number(body, "friction", b.Friction);
                b.StaticFriction = Number(body, "static_friction", b.StaticFriction);
                b.Restitution = Number(body, "restitution", 0);
                b.LinearDamping = Number(body, "linear_damping", b.LinearDamping);
                b.AngularDamping = Number(body, "angular_damping", b.AngularDamping);
                b.GravityScale = Number(body, "gravity_scale", 1);
                b.IsSensor = Flag(body, "sensor", false);
            }
            (o.Joint, o.SoftBody, o.Character) = ((Map)Get(m, "joint"), (Map)Get(m, "soft_body"), (Map)Get(m, "character"));
            (o.AudioSource, o.AudioListener) = ((Map)Get(m, "audio_source"), (Map)Get(m, "audio_listener"));
            if (Get(m, "script") != null) o.Script = (int)Whole(m, "script", 0);
            return o;
        }

        static Shape ReadShape(Map m)
        {
            var data = (Map)m["data"];
            var names = Each(m, "shapes", s => new ShapeKey { Name = Text(s, "name"), Rest = Number(s, "rest", 0) });
            var out_ = new Shape
            {
                Positions = Floats(data, "positions"), FaceSizes = Words(data, "face_sizes"),
                FaceVerts = Words(data, "face_verts"), Uvs = Floats(data, "uvs"),
                MoreUvs = Floats(data, "more_uvs"), Colors = Floats(data, "colors"),
                Edges = Words(data, "edges"), EdgeFlags = Words(data, "edge_flags"),
                FaceFlags = Words(data, "face_flags"), Slots = Words(m, "slots"),
                Joints = Texts(m, "joints"), Shapes = names, IsResult = Flag(m, "is_result", false),
                ToRig = Get(m, "to_rig") == null ? null : Floats(m, "to_rig"),
            };
            if (Get(data, "ties") is Map ties)
            {
                out_.HasTies = true;
                out_.PerVertex = (int)Whole(ties, "per_vertex", 4);
                (out_.Bones, out_.Weights) = (Words(ties, "bones"), Words(ties, "weights"));
                foreach (var s in Each(ties, "shapes", s => s))
                {
                    var number = (int)Whole(s, "morph", 0);
                    if (number < 0 || number >= names.Count) throw new FormatException();
                    (names[number].Verts, names[number].Shifts) = (Words(s, "verts"), Floats(s, "shifts"));
                }
            }
            out_.Check();
            return out_;
        }

        static Place ReadPlace(object json)
        {
            var (m, p) = (json as Map ?? new Map(), new Place());
            p.Translation = Floats(m, "translation", p.Translation);
            p.Rotation = Floats(m, "rotation", p.Rotation);
            p.Scale = Floats(m, "scale", p.Scale);
            return p;
        }

        // ---- values ----

        static object Get(Map m, string key) => m.TryGetValue(key, out var value) ? value : null;
        static string Text(Map m, string key) => (string)Get(m, key) ?? "";
        static bool Flag(Map m, string key, bool usual) => (bool)(Get(m, key) ?? usual);
        static long Whole(Map m, string key, long usual) =>
            Convert.ToInt64(Get(m, key) ?? usual, CultureInfo.InvariantCulture);
        static float Number(Map m, string key, float usual) => Maybe(m, key) ?? usual;
        static float? Maybe(Map m, string key) => Get(m, key) == null ? (float?)null
            : Convert.ToSingle(Get(m, key), CultureInfo.InvariantCulture);
        static List<string> Texts(Map m, string key) =>
            (Get(m, key) as List<object> ?? new List<object>()).Select(x => (string)x).ToList();
        static List<T> Each<T>(Map m, string key, Func<Map, T> read) =>
            (Get(m, key) as List<object> ?? new List<object>()).Select(x => read((Map)x)).ToList();

        static T[] Words<T>(Map m, string key, Func<object, T> one)
        {
            switch (Get(m, key))
            {
                case null: return new T[0];
                case string text:
                    var bytes = Convert.FromBase64String(text);
                    if (bytes.Length % 4 != 0) throw new FormatException();
                    var words = new T[bytes.Length / 4];
                    // All computers that Unity's editor runs on are little-endian, as packages are.
                    Buffer.BlockCopy(bytes, 0, words, 0, bytes.Length);
                    return words;
                case List<object> list: return list.Select(one).ToArray();
                default: throw new FormatException();
            }
        }

        static uint[] Words(Map m, string key) =>
            Words(m, key, x => Convert.ToUInt32(x, CultureInfo.InvariantCulture));
        static float[] Floats(Map m, string key) =>
            Words(m, key, x => Convert.ToSingle(x, CultureInfo.InvariantCulture));
        /// <summary>A list whose length is fixed.</summary>
        static float[] Floats(Map m, string key, float[] usual)
        {
            if (Get(m, key) == null) return usual;
            var list = Floats(m, key);
            if (list.Length != usual.Length) throw new FormatException();
            return list;
        }

        static string Pack<T>(T[] words)
        {
            var bytes = new byte[words.Length * 4];
            Buffer.BlockCopy(words, 0, bytes, 0, bytes.Length);
            return Convert.ToBase64String(bytes);
        }

        // ---- writing ----

        public string Write()
        {
            var m = new Map
            {
                ["format"] = Format, ["app"] = App,
                ["file"] = new Map { ["id"] = FileId, ["name"] = FileName, ["path"] = FilePath },
                ["collections"] = Collections.Select(c => new Map
                    { ["id"] = c.Id, ["name"] = c.Name, ["parent"] = c.Parent }),
                ["images"] = Images.Select(i => new Map
                    { ["name"] = i.Name, ["file"] = Convert.ToBase64String(i.Data) }),
                ["materials"] = Materials.Select(WriteMaterial),
                ["sounds"] = Sounds.Select(s => new Map
                    { ["name"] = s.Name, ["file"] = Convert.ToBase64String(s.Data) }),
                ["scripts"] = Scripts.Select(s => new Map { ["name"] = s.Name, ["source"] = s.Source }),
                ["rigs"] = Rigs.Select(WriteRig),
                ["objects"] = Objects.Select(WriteThing),
                ["removed"] = Removed, ["receipts"] = Receipts, ["warnings"] = Warnings,
            };
            if (Present != null) m["present"] = Present;
            if (Choices.Count > 0) m["choices"] = Choices.ToDictionary(c => c.Key, c => (object)c.Value);
            if (Wanted != "shared") m["wanted"] = Wanted;
            return Json.Write(m);
        }

        static Map WriteMaterial(Material from)
        {
            var m = WritePlain(from);
            if (from.Opacity != 1) m["opacity"] = from.Opacity;
            if (from.Surface == "mask") m["surface"] = new Map { ["type"] = "mask", ["cutoff"] = from.Cutoff };
            if (from.Surface == "blend") m["surface"] = new Map { ["type"] = "blend" };
            if (from.UsesVertexColors) m["vertex_colors"] = true;
            if (from.SecondUvs.Count > 0) m["second_uvs"] = from.SecondUvs;
            return m;
        }

        static Map WritePlain(Material m) => new Map
        {
            ["id"] = m.Id, ["name"] = m.Name, ["base_color"] = m.BaseColor, ["metallic"] = m.Metallic,
            ["roughness"] = m.Roughness, ["emissive"] = m.Emissive,
            ["emissive_strength"] = m.EmissiveStrength, ["normal_scale"] = m.NormalScale,
            ["textures"] = m.Textures.ToDictionary(t => t.Key, t => (object)t.Value),
        };

        static Map WriteRig(Skeleton r) => new Map
        {
            ["id"] = r.Id, ["object"] = r.Object, ["active"] = r.Active,
            ["bones"] = r.Bones.Select(b => new Map
                { ["name"] = b.Name, ["parent"] = b.Parent, ["rest"] = WritePlace(b.Rest) }),
            ["clips"] = r.Clips.Select(c => new Map
            {
                ["name"] = c.Name,
                ["channels"] = c.Channels.Select(h => new Map
                {
                    ["target"] = h.Target, ["property"] = h.Property, ["curve"] = h.Curve,
                    ["times"] = Pack(h.Times), ["values"] = Pack(h.Values),
                }),
            }),
        };

        static Map WritePlace(Place p) => new Map
            { ["translation"] = p.Translation, ["rotation"] = p.Rotation, ["scale"] = p.Scale };

        static Map WriteThing(Thing o)
        {
            var m = new Map
            {
                ["id"] = o.Id, ["name"] = o.Name, ["parent"] = o.Parent, ["bone"] = o.BoneName,
                ["transform"] = WritePlace(o.Place), ["visible"] = o.IsVisible,
                ["collections"] = o.Collections, ["materials"] = o.Materials,
                ["same_mesh"] = o.IsSameMesh, ["rig"] = o.Rig,
            };
            if (o.Mesh != null) m["mesh"] = WriteShape(o.Mesh);
            if (o.Light != null) m["light"] = WriteLight(o.Light);
            if (o.Camera != null)
            {
                var c = new Map { ["fov_y_degrees"] = o.Camera.Angle, ["near"] = o.Camera.Near };
                if (o.Camera.Far != null) c["far"] = o.Camera.Far.Value;
                if (o.Camera.OrthoHeight != null) c["ortho_height"] = o.Camera.OrthoHeight.Value;
                m["camera"] = c;
            }
            if (o.Body != null) m["body"] = WriteBody(o.Body);
            foreach (var (name, part) in new[] { ("joint", o.Joint), ("soft_body", o.SoftBody), ("character", o.Character),
                ("audio_source", o.AudioSource), ("audio_listener", o.AudioListener) })
                if (part != null) m[name] = part;
            if (o.Script != null) m["script"] = o.Script.Value;
            if (o.Driven != null) m["driven"] = o.Driven;
            return m;
        }

        static Map WriteLight(Light l)
        {
            var kind = new Map { ["type"] = l.Kind };
            if (l.Kind != "directional") kind["range"] = l.Range;
            if (l.Kind == "spot") (kind["angle_degrees"], kind["blend"]) = (l.Angle, l.Blend);
            if (l.Kind == "area") (kind["width"], kind["height"], kind["round"]) = (l.Width, l.Height, l.IsRound);
            return new Map
            {
                ["kind"] = kind, ["color"] = l.Color, ["intensity"] = l.Intensity,
                ["casts_shadow"] = l.CastsShadow, ["radius"] = l.Radius,
            };
        }

        static Map WriteBody(Body b)
        {
            var collider = new Map { ["type"] = b.Collider };
            if (b.Collider == "box") collider["half_size"] = b.HalfSize;
            if (b.Collider == "sphere" || b.Collider == "capsule") collider["radius"] = b.Radius;
            if (b.Collider == "capsule") collider["half_height"] = b.HalfHeight;
            if (b.Collider == "decomposed") collider["max_pieces"] = b.MaxPieces;
            var m = new Map
            {
                ["kind"] = b.Kind, ["collider"] = collider, ["friction"] = b.Friction,
                ["static_friction"] = b.StaticFriction, ["restitution"] = b.Restitution,
                ["linear_damping"] = b.LinearDamping, ["angular_damping"] = b.AngularDamping,
                ["gravity_scale"] = b.GravityScale, ["sensor"] = b.IsSensor,
            };
            if (b.Mass != null) m["mass"] = b.Mass.Value;
            return m;
        }

        static Map WriteShape(Shape s)
        {
            var data = new Map
            {
                ["positions"] = Pack(s.Positions), ["face_sizes"] = Pack(s.FaceSizes),
                ["face_verts"] = Pack(s.FaceVerts), ["uvs"] = Pack(s.Uvs), ["edges"] = Pack(s.Edges),
                ["edge_flags"] = Pack(s.EdgeFlags), ["face_flags"] = Pack(s.FaceFlags),
            };
            if (s.MoreUvs.Length > 0) data["more_uvs"] = Pack(s.MoreUvs);
            if (s.Colors.Length > 0) data["colors"] = Pack(s.Colors);
            if (s.HasTies)
                data["ties"] = new Map
                {
                    ["per_vertex"] = s.PerVertex, ["bones"] = Pack(s.Bones), ["weights"] = Pack(s.Weights),
                    ["shapes"] = s.Shapes.Select((k, i) => new Map
                        { ["morph"] = i, ["verts"] = Pack(k.Verts), ["shifts"] = Pack(k.Shifts) }),
                };
            return new Map
            {
                ["data"] = data, ["slots"] = Pack(s.Slots), ["joints"] = s.Joints,
                ["shapes"] = s.Shapes.Select(k => new Map { ["name"] = k.Name, ["rest"] = k.Rest }),
                ["to_rig"] = s.ToRig, ["is_result"] = s.IsResult,
            };
        }
    }
}
