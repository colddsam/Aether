using System;
using System.Collections.Generic;
using UnityEngine;

namespace Aether
{
    /// <summary>Remembers under which ID Aether knows each thing of a scene. It sits on an object of
    /// its own that is left out of games.</summary>
    [AddComponentMenu("")]
    [DisallowMultipleComponent]
    public sealed class AetherLinked : MonoBehaviour
    {
        [Serializable]
        public struct Entry
        {
            public string id;
            public UnityEngine.Object thing;
            /// <summary>What Aether knows about it and Unity has no place for, as JSON.</summary>
            public string note;
        }

        public string file = "";
        public List<Entry> entries = new List<Entry>();
    }
}
