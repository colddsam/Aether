using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text;
using System.Threading.Tasks;

namespace Aether.Core
{
    /// <summary>Talks to the Aether editor on this computer.</summary>
    public class Client
    {
        const int Protocol = 1;
        readonly string file;
        readonly HttpClient http;

        /// <summary>`file` is where the editor writes its port and key while its link is on.</summary>
        public Client(string file)
        {
            this.file = file;
            // Always this computer, and past any proxy.
            var handler = new HttpClientHandler { UseProxy = false, AllowAutoRedirect = false };
            http = new HttpClient(handler) { Timeout = TimeSpan.FromSeconds(130) };
        }

        public static string AddressFile()
        {
            var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            var local = Environment.GetEnvironmentVariable("LOCALAPPDATA");
            var folder = Path.DirectorySeparatorChar == '\\' ? local ?? ""
                : Directory.Exists("/System/Library") ? Path.Combine(home, "Library")
                : Path.Combine(home, ".local", "share");
            return Path.Combine(folder, "Aether", "blender-link.json");
        }

        /// <summary>Sends one request. The answer is read on the way, so that the program does not
        /// have to wait for it.</summary>
        public async Task<object> Ask(string path, string body)
        {
            string address, key;
            try
            {
                var found = (Dictionary<string, object>)Json.Read(File.ReadAllText(file));
                if ((long)found["protocol"] != Protocol)
                    throw new AetherException("This package does not fit this version of Aether.");
                address = "http://127.0.0.1:" + (long)found["port"] + "/link/v1/" + path;
                key = (string)found["key"];
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException
                || e is KeyNotFoundException || e is InvalidCastException)
            {
                throw new AetherException("Aether is not there. Turn on File > Blender link in Aether.");
            }
            var request = new HttpRequestMessage(body == null ? HttpMethod.Get : HttpMethod.Post, address);
            request.Headers.Add("X-Aether-Key", key);
            if (body != null)
                request.Content = new StringContent(body, Encoding.UTF8, "application/json");
            string text;
            bool isGood;
            try
            {
                using (var response = await http.SendAsync(request).ConfigureAwait(false))
                {
                    isGood = response.IsSuccessStatusCode;
                    text = Encoding.UTF8.GetString(await response.Content.ReadAsByteArrayAsync().ConfigureAwait(false));
                }
            }
            catch (Exception e) when (e is HttpRequestException || e is TaskCanceledException)
            {
                throw new AetherException("Aether does not answer. Is it still open, and its link on?");
            }
            if (isGood) return Json.Read(text);
            string why = null;
            try
            {
                why = (Json.Read(text) as Dictionary<string, object>)?["error"] as string;
            }
            catch (Exception e) when (e is AetherException || e is KeyNotFoundException) { }
            throw new AetherException(why ?? "Aether refused the request.");
        }
    }

    public class Conflict
    {
        public string Id, Name, Field;
    }

    public class Report
    {
        public int Added, Changed, Removed;
        public List<Conflict> Conflicts = new List<Conflict>();
        public List<string> Warnings = new List<string>();

        internal static List<Conflict> ReadConflicts(object json) => ((List<object>)json)
            .Cast<Dictionary<string, object>>().Select(c => new Conflict
                { Id = (string)c["id"], Name = (string)c["name"], Field = (string)c["field"] }).ToList();

        internal static Report Read(object json)
        {
            var m = (Dictionary<string, object>)json;
            return new Report
            {
                Added = (int)(long)m["added"], Changed = (int)(long)m["changed"], Removed = (int)(long)m["removed"],
                Conflicts = ReadConflicts(m["conflicts"]), Warnings = ((List<object>)m["warnings"]).Cast<string>().ToList(),
            };
        }

        public override string ToString()
        {
            var parts = new[] { (Added, "added"), (Changed, "changed"), (Removed, "removed"),
                (Conflicts.Select(c => c.Id).Distinct().Count(), "changed on both sides") };
            var said = parts.Where(p => p.Item1 > 0).Select(p => p.Item1 + " " + p.Item2).ToList();
            return said.Count > 0 ? string.Join(", ", said) : "nothing new";
        }
    }

    /// <summary>The scene of the program that is linked. Called on its main thread only. Packages
    /// are in Unity's axes.</summary>
    public interface IScene
    {
        string App { get; }
        string FileId { get; }
        /// <summary>Everything in the scene, with the IDs of all of it in `Present`.</summary>
        Package Read();
        /// <summary>Takes over what is new, as one step to undo. Returns what was lost.</summary>
        List<string> Write(Package news);
    }

    /// <summary>Keeps a scene and Aether in step. Each exchange asks questions, and goes on with
    /// the answer when the program calls `Tick`, which never waits.</summary>
    public class Link
    {
        const double Quiet = 0.3, News = 0.5, Retry = 2;

        class Question
        {
            public string Path, Body;
            public Task<object> Answer;
            public object Result => Answer.Result;
        }

        readonly IScene scene;
        readonly Client client;
        /// <summary>Checksums of meshes as they were when both agreed: here, and what Aether calls
        /// that version.</summary>
        readonly Dictionary<string, (string Here, string There)> known = new Dictionary<string, (string, string)>();
        IEnumerator<Question> job;
        int edits;
        bool hasChanges;
        double changedAt, nextNews;
        long serial = -1;

        public bool IsLive { get; private set; }
        public bool IsBusy => job != null;
        public string Message { get; private set; } = "";
        public bool IsError { get; private set; }
        public List<Conflict> Conflicts { get; private set; } = new List<Conflict>();
        public List<string> Warnings { get; private set; } = new List<string>();

        public Link(IScene scene, Client client) => (this.scene, this.client) = (scene, client);

        /// <summary>The user changed something.</summary>
        public void Edited(double now)
        {
            edits++;
            (hasChanges, changedAt) = (true, now);
        }

        public void SetLive(bool isLive)
        {
            (IsLive, hasChanges, changedAt, nextNews, serial) = (isLive, isLive, 0, 0, -1);
            Say(isLive ? "Connecting" : "The live link is off");
        }

        public void Send() => Start(Push(null));
        /// <summary>`wanted` is shared, selection or all.</summary>
        public void Fetch(string wanted) => Start(Pull(wanted));
        /// <summary>Decides about what both sides changed. Without an ID, about all of it.</summary>
        public void Resolve(string id, bool keepsAether) => Start(Decide(id, keepsAether));

        void Say(string text, bool isError = false) => (Message, IsError) = (text, isError);

        void Start(IEnumerable<Question> exchange)
        {
            if (job != null) throw new AetherException("The last exchange is still running.");
            job = exchange.GetEnumerator();
            Advance();
        }

        void Advance()
        {
            try
            {
                if (job.MoveNext())
                {
                    var question = job.Current;
                    question.Answer = Task.Run(() => client.Ask(question.Path, question.Body));
                    return;
                }
                job = null;
            }
            catch (Exception)
            {
                job = null;
                throw;
            }
        }

        /// <summary>Goes on with what is to be done. `now` is in seconds.</summary>
        public void Tick(double now)
        {
            if (job != null)
            {
                if (!job.Current.Answer.IsCompleted) return;
                try
                {
                    var failure = job.Current.Answer.Exception?.GetBaseException();
                    if (failure == null) Advance();
                    else
                    {
                        job = null;
                        throw failure is AetherException ? failure : new AetherException(failure.Message);
                    }
                }
                catch (Exception e)
                {
                    // What was not sent is still to be sent.
                    (hasChanges, changedAt, nextNews) = (true, now + Retry, now + Retry);
                    Say(e.Message, true);
                    if (e is AetherException) return;
                    // A live link must not fail again and again.
                    IsLive = false;
                    throw;
                }
            }
            if (!IsLive || job != null) return;
            if (hasChanges)
            {
                if (now - changedAt >= Quiet) Start(Push(null));
            }
            else if (now >= nextNews)
            {
                nextNews = now + News;
                Start(Listen());
            }
        }

        Question Post(string path, Package package) => new Question { Path = path, Body = package.Write() };
        Question Known() => Post("known", new Package { FileId = scene.FileId, App = scene.App });

        static string Sum(Shape mesh)
        {
            var p = new Package();
            p.Objects.Add(new Thing { Mesh = mesh });
            using (var sha = SHA256.Create())
                return Convert.ToBase64String(sha.ComputeHash(Encoding.UTF8.GetBytes(p.Write())));
        }

        /// <summary>The scene in Aether's axes. Meshes that Aether has already are left out, unless
        /// `all` names them. Also returns the checksums of all meshes.</summary>
        (Package, Dictionary<string, string>) Read(object there, ICollection<string> all)
        {
            var package = scene.Read();
            Axes.Mirror(package);
            var sums = new Dictionary<string, string>();
            var versions = (Dictionary<string, object>)there;
            foreach (var o in package.Objects.Where(o => o.Mesh != null))
            {
                sums[o.Id] = Sum(o.Mesh);
                if (all != null && all.Contains(o.Id)) continue;
                if (known.TryGetValue(o.Id, out var old) && old.Here == sums[o.Id]
                    && versions.TryGetValue(o.Id, out var version) && old.There == (string)version)
                    (o.Mesh, o.IsSameMesh) = (null, true);
            }
            return (package, sums);
        }

        void Remember(Dictionary<string, string> sums, IEnumerable<string> except, object there)
        {
            var left = new HashSet<string>(except);
            foreach (var pair in (Dictionary<string, object>)there)
                if (sums.TryGetValue(pair.Key, out var sum) && !left.Contains(pair.Key))
                    known[pair.Key] = (sum, (string)pair.Value);
        }

        IEnumerable<Question> Push(Dictionary<string, string> choices)
        {
            var question = Known();
            yield return question;
            hasChanges = false;
            var (package, sums) = Read(question.Result, null);
            if (choices != null) package.Choices = choices;
            question = Post("push", package);
            yield return question;
            var report = Report.Read(question.Result);
            question = Known();
            yield return question;
            Remember(sums, report.Conflicts.Select(c => c.Id), question.Result);
            (Conflicts, Warnings) = (report.Conflicts, package.Warnings.Concat(report.Warnings).Distinct().ToList());
            Say("To Aether: " + report);
        }

        IEnumerable<Question> Pull(string wanted)
        {
            var question = Known();
            yield return question;
            var there = question.Result;
            Package news = null;
            for (var attempt = 0; ; attempt++)
            {
                var before = edits;
                var (package, _) = Read(there, null);
                package.Wanted = wanted;
                question = Post("pull", package);
                yield return question;
                var answer = (Dictionary<string, object>)question.Result;
                Conflicts = Report.ReadConflicts(answer["conflicts"]);
                news = Package.Read(answer["package"]);
                if (before == edits) break;
                if (attempt == 4)
                    throw new AetherException("The scene keeps changing. Try again when it is still.");
            }
            var count = news.Objects.Count + news.Materials.Count + news.Rigs.Count + news.Collections.Count
                + news.Removed.Count;
            if (count == 0)
            {
                Say("From Aether: nothing new");
                yield break;
            }
            var meshes = news.Objects.Where(o => o.Mesh != null).Select(o => o.Id).ToList();
            Axes.Mirror(news);
            var (edited, warnings) = (hasChanges, scene.Write(news));
            // Unity may have told about the changes that were just made here.
            hasChanges = edited;
            // What arrived is read again, because not everything stays as it was sent.
            var (back, sums) = Read(there, meshes);
            back.Objects.RemoveAll(o => !news.Receipts.ContainsKey(o.Id));
            back.Materials.RemoveAll(m => !news.Receipts.ContainsKey(m.Id));
            back.Rigs.RemoveAll(r => !news.Receipts.ContainsKey(r.Id));
            back.Collections.RemoveAll(c => !news.Receipts.ContainsKey(c.Id));
            back.Receipts = news.Receipts;
            back.Present = null;
            question = Post("confirm", back);
            yield return question;
            question = Known();
            yield return question;
            Remember(sums.Where(s => meshes.Contains(s.Key)).ToDictionary(s => s.Key, s => s.Value),
                new string[0], question.Result);
            Warnings = news.Warnings.Concat(warnings).Distinct().ToList();
            Say("From Aether: " + count + (count == 1 ? " thing" : " things"));
        }

        IEnumerable<Question> Decide(string id, bool keepsAether)
        {
            var ids = id != null ? new[] { id } : Conflicts.Select(c => c.Id).Distinct().ToArray();
            var choices = ids.ToDictionary(i => i, _ => keepsAether ? "aether" : "other");
            foreach (var question in Push(choices)) yield return question;
            if (!keepsAether) yield break;
            foreach (var question in Pull("shared")) yield return question;
        }

        IEnumerable<Question> Listen()
        {
            var question = new Question
            {
                Path = "news?file=" + Uri.EscapeDataString(scene.FileId) + "&app=" + Uri.EscapeDataString(scene.App),
            };
            yield return question;
            var news = (Dictionary<string, object>)question.Result;
            if (IsError) Say("Live");
            // Each state of the scene is fetched only once, also if something waits for a decision.
            if ((bool)news["busy"] || (long)news["changes"] == 0 || (long)news["serial"] == serial) yield break;
            serial = (long)news["serial"];
            foreach (var next in Pull("shared")) yield return next;
        }
    }
}
