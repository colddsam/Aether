using UnityEngine;

namespace Aether
{
    /// <summary>Keeps a script of Aether with its object. It runs in Aether only, and does nothing
    /// here. Changes to its text go back to Aether.</summary>
    [AddComponentMenu("Aether/Aether script")]
    [DisallowMultipleComponent]
    public sealed class AetherScript : MonoBehaviour
    {
        public string label = "Script";
        [TextArea(5, 30)]
        public string code = "";
        /// <summary>The nodes of a visual script, as JSON. Then there is no text.</summary>
        [HideInInspector]
        public string graph = "";
    }
}
