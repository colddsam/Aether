using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;

namespace Aether.Core
{
    /// <summary>A message for the user.</summary>
    public class AetherException : Exception
    {
        public AetherException(string message) : base(message) { }
    }

    /// <summary>Reads and writes JSON as plain objects: dictionaries, lists, strings, long, double,
    /// bool and null. Nothing in this folder knows Unity, so that it can be tested without it.</summary>
    public static class Json
    {
        const int Deepest = 64;

        public static object Read(string text)
        {
            var reader = new Reader { Text = text };
            var value = reader.Value(0);
            reader.Space();
            if (reader.At < text.Length) throw reader.Wrong();
            return value;
        }

        public static string Write(object value)
        {
            var text = new StringBuilder();
            Write(value, text);
            return text.ToString();
        }

        static void Write(object value, StringBuilder text)
        {
            switch (value)
            {
                case null: text.Append("null"); break;
                case bool b: text.Append(b ? "true" : "false"); break;
                case string s: Write(s, text); break;
                case float f: Number(f, f.ToString("G9", CultureInfo.InvariantCulture), text); break;
                case double d: Number(d, d.ToString("G17", CultureInfo.InvariantCulture), text); break;
                case IDictionary<string, object> map:
                    text.Append('{');
                    var isFirst = true;
                    foreach (var pair in map)
                    {
                        if (!isFirst) text.Append(',');
                        isFirst = false;
                        Write(pair.Key, text);
                        text.Append(':');
                        Write(pair.Value, text);
                    }
                    text.Append('}');
                    break;
                case System.Collections.IEnumerable list:
                    text.Append('[');
                    var isStart = true;
                    foreach (var item in list)
                    {
                        if (!isStart) text.Append(',');
                        isStart = false;
                        Write(item, text);
                    }
                    text.Append(']');
                    break;
                default: text.Append(Convert.ToString(value, CultureInfo.InvariantCulture)); break;
            }
        }

        static void Number(double value, string written, StringBuilder text)
        {
            if (double.IsNaN(value) || double.IsInfinity(value))
                throw new AetherException("Something in the scene is not a number.");
            text.Append(written);
        }

        static void Write(string s, StringBuilder text)
        {
            text.Append('"');
            foreach (var c in s)
            {
                if (c == '"' || c == '\\') text.Append('\\').Append(c);
                else if (c < ' ') text.Append("\\u").Append(((int)c).ToString("x4"));
                else text.Append(c);
            }
            text.Append('"');
        }

        class Reader
        {
            public string Text;
            public int At;

            public AetherException Wrong() =>
                new AetherException("This is no proper JSON (at character " + At + ").");

            public void Space()
            {
                while (At < Text.Length && " \t\r\n".IndexOf(Text[At]) >= 0) At++;
            }

            bool Takes(char c)
            {
                Space();
                if (At >= Text.Length || Text[At] != c) return false;
                At++;
                return true;
            }

            object Word(string word, object value)
            {
                if (string.CompareOrdinal(Text, At, word, 0, word.Length) != 0) throw Wrong();
                At += word.Length;
                return value;
            }

            public object Value(int depth)
            {
                Space();
                if (At >= Text.Length || depth > Deepest) throw Wrong();
                switch (Text[At])
                {
                    case '{': return Map(depth);
                    case '[': return List(depth);
                    case '"': return String();
                    case 't': return Word("true", true);
                    case 'f': return Word("false", false);
                    case 'n': return Word("null", null);
                    default: return Number();
                }
            }

            Dictionary<string, object> Map(int depth)
            {
                var map = new Dictionary<string, object>();
                At++;
                if (Takes('}')) return map;
                do
                {
                    Space();
                    if (At >= Text.Length || Text[At] != '"') throw Wrong();
                    var key = String();
                    if (!Takes(':')) throw Wrong();
                    map[key] = Value(depth + 1);
                } while (Takes(','));
                if (!Takes('}')) throw Wrong();
                return map;
            }

            List<object> List(int depth)
            {
                var list = new List<object>();
                At++;
                if (Takes(']')) return list;
                do list.Add(Value(depth + 1)); while (Takes(','));
                if (!Takes(']')) throw Wrong();
                return list;
            }

            object Number()
            {
                var start = At;
                while (At < Text.Length && "+-.eE0123456789".IndexOf(Text[At]) >= 0) At++;
                var word = Text.Substring(start, At - start);
                // Entities are numbers that must come back exactly.
                if (long.TryParse(word, NumberStyles.AllowLeadingSign, CultureInfo.InvariantCulture,
                    out var whole)) return whole;
                if (double.TryParse(word, NumberStyles.Float, CultureInfo.InvariantCulture,
                    out var number)) return number;
                throw Wrong();
            }

            string String()
            {
                var start = ++At;
                // Long lists are one string without anything special, so they are taken in one go.
                while (At < Text.Length && Text[At] != '"' && Text[At] != '\\') At++;
                if (At >= Text.Length) throw Wrong();
                if (Text[At] == '"') return Text.Substring(start, At++ - start);
                var text = new StringBuilder(Text, start, At - start, At - start + 16);
                while (At < Text.Length)
                {
                    var c = Text[At++];
                    if (c == '"') return text.ToString();
                    if (c != '\\')
                    {
                        text.Append(c);
                        continue;
                    }
                    if (At >= Text.Length) break;
                    c = Text[At++];
                    var known = "\"\\/bfnrt".IndexOf(c);
                    if (known >= 0) text.Append("\"\\/\b\f\n\r\t"[known]);
                    else if (c == 'u' && At + 4 <= Text.Length && ushort.TryParse(
                        Text.Substring(At, 4), NumberStyles.AllowHexSpecifier,
                        CultureInfo.InvariantCulture, out var code))
                    {
                        text.Append((char)code);
                        At += 4;
                    }
                    else throw Wrong();
                }
                throw Wrong();
            }
        }
    }
}
