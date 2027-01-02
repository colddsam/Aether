// Only the names and types of what the package uses of Unity, so that a C# compiler can check its
// code without Unity. Nothing in here does anything, and that it compiles says nothing about how
// it behaves. Signatures follow the scripting reference of Unity 6000.3.
#pragma warning disable CS0067, CS0649, CS0660, CS0661, CS0169
using System;
using System.Collections;
using System.Collections.Generic;

namespace Unity.Collections
{
    public enum Allocator { Temp }
    public struct NativeArray<T> : IDisposable where T : struct
    {
        public NativeArray(int length, Allocator allocator) { }
        public T this[int i] { get => default; set { } }
        public int Length => 0;
        public void Dispose() { }
    }
}

namespace UnityEngine
{
    public class Object
    {
        public string name { get; set; }
        public HideFlags hideFlags { get; set; }
        public static bool operator ==(Object a, Object b) => ReferenceEquals(a, b);
        public static bool operator !=(Object a, Object b) => !ReferenceEquals(a, b);
        public static void DestroyImmediate(Object o) { }
    }
    [Flags] public enum HideFlags { None, HideInHierarchy = 1, DontSaveInEditor = 4 }
    public class AddComponentMenu : Attribute { public AddComponentMenu(string name) { } }
    public class DisallowMultipleComponent : Attribute { }
    public class TextAreaAttribute : Attribute { public TextAreaAttribute(int minLines, int maxLines) { } }
    public class HideInInspector : Attribute { }
    public class Component : Object
    {
        public Transform transform => null;
        public GameObject gameObject => null;
        public T[] GetComponents<T>() => null;
        public bool TryGetComponent<T>(out T found) { found = default; return false; }
    }
    public class Behaviour : Component { public bool enabled { get; set; } }
    public class MonoBehaviour : Behaviour { }
    public sealed class GameObject : Object
    {
        public GameObject() { }
        public GameObject(string name) { }
        public string tag { get; set; }
        public Transform transform => null;
        public bool activeSelf => false;
        public SceneManagement.Scene scene => default;
        public void SetActive(bool isActive) { }
        public T AddComponent<T>() where T : Component => null;
        public Component AddComponent(Type type) => null;
        public bool TryGetComponent<T>(out T found) { found = default; return false; }
        public T[] GetComponents<T>() => null;
        public T[] GetComponentsInChildren<T>(bool withInactive) => null;
    }
    public class Transform : Component, IEnumerable
    {
        public Vector3 localPosition { get; set; }
        public Quaternion localRotation { get; set; }
        public Vector3 localScale { get; set; }
        public Vector3 localEulerAngles { get; set; }
        public Transform parent { get; set; }
        public int childCount => 0;
        public Matrix4x4 worldToLocalMatrix => default;
        public Matrix4x4 localToWorldMatrix => default;
        public void SetParent(Transform parent, bool worldPositionStays) { }
        public Transform Find(string path) => null;
        public Vector3 TransformPoint(Vector3 p) => p;
        public Vector3 InverseTransformPoint(Vector3 p) => p;
        public bool IsChildOf(Transform t) => false;
        public IEnumerator GetEnumerator() => null;
    }
    public struct Vector2 { public float x, y; public Vector2(float x, float y) => (this.x, this.y) = (x, y); }
    public struct Vector3
    {
        public float x, y, z;
        public Vector3(float x, float y, float z) => (this.x, this.y, this.z) = (x, y, z);
        public float this[int i] { get => 0; set { } }
        public static Vector3 zero => default;
        public static Vector3 one => default;
        public float magnitude => 0;
        public float sqrMagnitude => 0;
        public static float Dot(Vector3 a, Vector3 b) => 0;
        public static Vector3 Cross(Vector3 a, Vector3 b) => a;
        public static Vector3 Scale(Vector3 a, Vector3 b) => a;
        public static Vector3 operator +(Vector3 a, Vector3 b) => a;
        public static Vector3 operator -(Vector3 a, Vector3 b) => a;
        public static Vector3 operator *(Vector3 a, float b) => a;
        public static Vector3 operator *(float a, Vector3 b) => b;
    }
    public struct Vector4 { public static implicit operator Vector3(Vector4 v) => default; }
    public struct Quaternion
    {
        public float x, y, z, w;
        public Quaternion(float x, float y, float z, float w) => (this.x, this.y, this.z, this.w) = (x, y, z, w);
        public float this[int i] { get => 0; set { } }
        public static Quaternion identity => default;
        public Quaternion normalized => this;
        public static Quaternion Euler(float x, float y, float z) => default;
        public static Quaternion LookRotation(Vector3 forward, Vector3 upwards) => default;
    }
    public struct Matrix4x4
    {
        public float this[int row, int column] { get => 0; set { } }
        public static Matrix4x4 identity => default;
        public Matrix4x4 inverse => this;
        public static Matrix4x4 TRS(Vector3 p, Quaternion r, Vector3 s) => default;
        public Vector4 GetColumn(int i) => default;
        public Vector3 MultiplyPoint3x4(Vector3 p) => p;
        public static Matrix4x4 operator *(Matrix4x4 a, Matrix4x4 b) => a;
    }
    public struct Bounds
    {
        public Bounds(Vector3 center, Vector3 size) => (this.center, this.size, extents) = (center, size, size);
        public Vector3 center { get; set; }
        public Vector3 extents { get; set; }
        public Vector3 size { get; set; }
        public void Encapsulate(Vector3 p) { }
        public void Expand(float amount) { }
    }
    public struct Color
    {
        public float r, g, b, a;
        public Color(float r, float g, float b) => (this.r, this.g, this.b, a) = (r, g, b, 1);
        public Color(float r, float g, float b, float a) => (this.r, this.g, this.b, this.a) = (r, g, b, a);
        public static Color white => default;
        public static Color black => default;
        public Color gamma => this;
        public float maxColorComponent => 0;
        public static Color operator *(Color a, Color b) => a;
    }
    public struct Color32 { public byte r, g, b, a; public Color32(byte r, byte g, byte b, byte a) => (this.r, this.g, this.b, this.a) = (r, g, b, a); }
    public struct Hash128 { }
    public static class Mathf
    {
        public static float Clamp01(float x) => x;
        public static float Max(float a, float b) => a;
        public static float Abs(float x) => x;
        public static float Clamp(float x, float min, float max) => x;
        public static Color CorrelatedColorTemperatureToRGB(float kelvin) => default;
    }
    public static class Debug
    {
        public static void LogWarning(object o) { }
        public static void LogError(object o) { }
    }
    public static class Application { public static string unityVersion => ""; }

    public class Shader : Object { public static Shader Find(string name) => null; }
    [Flags] public enum MaterialGlobalIlluminationFlags { None, RealtimeEmissive, BakedEmissive, EmissiveIsBlack = 4 }
    public class Material : Object
    {
        public Material(Shader shader) { }
        public Material(Material source) { }
        public Shader shader { get; set; }
        public MaterialGlobalIlluminationFlags globalIlluminationFlags { get; set; }
        public void SetColor(string name, Color c) { }
        public void SetFloat(string name, float x) { }
        public void SetTexture(string name, Texture t) { }
        public Color GetColor(string name) => default;
        public float GetFloat(string name) => 0;
        public Texture GetTexture(string name) => null;
        public bool HasProperty(string name) => false;
        public void EnableKeyword(string name) { }
        public void DisableKeyword(string name) { }
        public bool IsKeywordEnabled(string name) => false;
        public int renderQueue { get; set; }
        public void SetOverrideTag(string tag, string value) { }
    }
    public enum TextureFormat { RGBA32 }
    public class Texture : Object
    {
        public int width => 0;
        public int height => 0;
        public virtual bool isReadable => false;
        public Hash128 imageContentsHash { get; set; }
    }
    public sealed class Texture2D : Texture
    {
        public Texture2D(int width, int height, TextureFormat format, bool mipChain, bool linear) { }
        public Color32[] GetPixels32() => null;
        public void SetPixels32(Color32[] colors) { }
    }
    public static class ImageConversion
    {
        public static byte[] EncodeToPNG(this Texture2D t) => null;
        public static bool LoadImage(this Texture2D t, byte[] data) => false;
    }

    public enum MeshTopology { Triangles, Quads = 2 }
    public enum SkinWeights { OneBone = 1, TwoBones = 2, FourBones = 4, Unlimited = 255 }
    public sealed class QualitySettings : Object { public static SkinWeights skinWeights { get; set; } }
    public struct BoneWeight1 { public float weight { get; set; } public int boneIndex { get; set; } }
    public sealed class Mesh : Object
    {
        public Rendering.IndexFormat indexFormat { get; set; }
        public Vector3[] vertices { get; set; }
        public Vector3[] normals { get; set; }
        public Vector2[] uv { get; set; }
        public Color[] colors { get; set; }
        public void GetUVs(int channel, List<Vector2> uvs) { }
        public void SetUVs(int channel, List<Vector2> uvs) { }
        public void SetColors(List<Color> colors) { }
        public Unity.Collections.NativeArray<byte> GetBonesPerVertex() => default;
        public Unity.Collections.NativeArray<BoneWeight1> GetAllBoneWeights() => default;
        public Matrix4x4[] bindposes { get; set; }
        public Bounds bounds { get; set; }
        public int vertexCount => 0;
        public int subMeshCount { get; set; }
        public int blendShapeCount => 0;
        public MeshTopology GetTopology(int submesh) => default;
        public int[] GetIndices(int submesh) => null;
        public void SetTriangles(int[] triangles, int submesh) { }
        public void SetBoneWeights(Unity.Collections.NativeArray<byte> bonesPerVertex, Unity.Collections.NativeArray<BoneWeight1> weights) { }
        public string GetBlendShapeName(int i) => null;
        public int GetBlendShapeIndex(string name) => 0;
        public int GetBlendShapeFrameCount(int i) => 0;
        public float GetBlendShapeFrameWeight(int i, int frame) => 0;
        public void GetBlendShapeFrameVertices(int i, int frame, Vector3[] vertices, Vector3[] normals, Vector3[] tangents) { }
        public void AddBlendShapeFrame(string name, float weight, Vector3[] vertices, Vector3[] normals, Vector3[] tangents) { }
        public void RecalculateTangents() { }
        public void RecalculateBounds() { }
    }
    public sealed class MeshFilter : Component { public Mesh sharedMesh { get; set; } }
    public class Renderer : Component
    {
        public bool enabled { get; set; }
        public Material[] sharedMaterials { get; set; }
        public Bounds localBounds { get; set; }
    }
    public class MeshRenderer : Renderer { }
    public class SkinnedMeshRenderer : Renderer
    {
        public Mesh sharedMesh { get; set; }
        public Transform[] bones { get; set; }
        public Transform rootBone { get; set; }
        public float GetBlendShapeWeight(int i) => 0;
        public void SetBlendShapeWeight(int i, float x) { }
    }
    public enum LightType { Spot, Directional, Point, Rectangle, Disc, Pyramid, Box, Tube }
    public enum LightShadows { None, Hard, Soft }
    public sealed class Light : Behaviour
    {
        public LightType type { get; set; }
        public Color color { get; set; }
        public bool useColorTemperature { get; set; }
        public float colorTemperature { get; set; }
        public float intensity { get; set; }
        public float range { get; set; }
        public float spotAngle { get; set; }
        public float innerSpotAngle { get; set; }
        public Vector2 areaSize { get; set; }
        public LightShadows shadows { get; set; }
    }
    public sealed class Camera : Behaviour
    {
        public float fieldOfView { get; set; }
        public float nearClipPlane { get; set; }
        public float farClipPlane { get; set; }
        public bool orthographic { get; set; }
        public float orthographicSize { get; set; }
    }

    public class PhysicsMaterial : Object
    {
        public PhysicsMaterial(string name) { }
        public float dynamicFriction { get; set; }
        public float staticFriction { get; set; }
        public float bounciness { get; set; }
    }
    public class Rigidbody : Component
    {
        public bool isKinematic { get; set; }
        public bool useGravity { get; set; }
        public float mass { get; set; }
        public float linearDamping { get; set; }
        public float angularDamping { get; set; }
    }
    public class Collider : Component
    {
        public bool isTrigger { get; set; }
        public Rigidbody attachedRigidbody => null;
        public PhysicsMaterial sharedMaterial { get; set; }
    }
    public class BoxCollider : Collider { public Vector3 center { get; set; } public Vector3 size { get; set; } }
    public class SphereCollider : Collider { public Vector3 center { get; set; } public float radius { get; set; } }
    public class CapsuleCollider : Collider
    {
        public Vector3 center { get; set; }
        public float radius { get; set; }
        public float height { get; set; }
        public int direction { get; set; }
    }
    public class MeshCollider : Collider { public Mesh sharedMesh { get; set; } public bool convex { get; set; } }

    public class CharacterController : Collider
    {
        public Vector3 center { get; set; }
        public float radius { get; set; }
        public float height { get; set; }
        public float slopeLimit { get; set; }
        public float stepOffset { get; set; }
    }
    public class Joint : Component
    {
        public Rigidbody connectedBody { get; set; }
        public Vector3 axis { get; set; }
        public Vector3 anchor { get; set; }
        public Vector3 connectedAnchor { get; set; }
        public bool autoConfigureConnectedAnchor { get; set; }
    }
    public class FixedJoint : Joint { }
    public struct JointLimits { public float min { get; set; } public float max { get; set; } }
    public class HingeJoint : Joint { public bool useLimits { get; set; } public JointLimits limits { get; set; } }
    public enum ConfigurableJointMotion { Locked, Limited, Free }
    public struct SoftJointLimit { public float limit { get; set; } }
    public struct SoftJointLimitSpring { public float spring { get; set; } public float damper { get; set; } }
    public class ConfigurableJoint : Joint
    {
        public ConfigurableJointMotion xMotion { get; set; }
        public ConfigurableJointMotion yMotion { get; set; }
        public ConfigurableJointMotion zMotion { get; set; }
        public ConfigurableJointMotion angularXMotion { get; set; }
        public ConfigurableJointMotion angularYMotion { get; set; }
        public ConfigurableJointMotion angularZMotion { get; set; }
        public SoftJointLimit linearLimit { get; set; }
        public SoftJointLimitSpring linearLimitSpring { get; set; }
    }
    public struct ClothSkinningCoefficient { public float maxDistance, collisionSphereDistance; }
    public sealed class Cloth : Component
    {
        public Vector3[] vertices => null;
        public ClothSkinningCoefficient[] coefficients { get; set; }
        public float stretchingStiffness { get; set; }
        public float bendingStiffness { get; set; }
        public float friction { get; set; }
        public float damping { get; set; }
    }

    public sealed class AudioClip : Object { public float length => 0; }
    public enum AudioRolloffMode { Logarithmic, Linear, Custom }
    public sealed class AudioListener : Behaviour { }
    public sealed class AudioSource : Behaviour
    {
        public AudioClip clip { get; set; }
        public float volume { get; set; }
        public float pitch { get; set; }
        public bool loop { get; set; }
        public bool playOnAwake { get; set; }
        public float spatialBlend { get; set; }
        public AudioRolloffMode rolloffMode { get; set; }
        public float minDistance { get; set; }
        public float maxDistance { get; set; }
        public float dopplerLevel { get; set; }
        public float reverbZoneMix { get; set; }
    }

    public struct Keyframe
    {
        public Keyframe(float time, float value, float inTangent, float outTangent) => (this.time, this.outTangent) = (time, outTangent);
        public float time { get; set; }
        public float outTangent { get; set; }
    }
    public class AnimationCurve
    {
        public AnimationCurve(params Keyframe[] keys) { }
        public Keyframe[] keys { get; set; }
        public int length => 0;
        public float Evaluate(float time) => 0;
    }
    public class Motion : Object { }
    public sealed class AnimationClip : Motion
    {
        public float frameRate { get; set; }
        public bool humanMotion => false;
    }
    public class RuntimeAnimatorController : Object { public AnimationClip[] animationClips => null; }
    public class Animator : Behaviour { public RuntimeAnimatorController runtimeAnimatorController { get; set; } }
    public sealed class Animation : Behaviour { public AnimationClip clip { get; set; } }

    public class GUIContent { public GUIContent(string text) { } public GUIContent(string text, string tooltip) { } }
    public class GUIStyle { }
    public class GUILayoutOption { }
    public static class GUIUtility { public static int hotControl { get; set; } }
    public static class GUILayout
    {
        public static bool Button(string text, params GUILayoutOption[] options) => false;
        public static bool Button(GUIContent content, params GUILayoutOption[] options) => false;
        public static void Label(string text, GUIStyle style, params GUILayoutOption[] options) { }
        public static GUILayoutOption ExpandWidth(bool expand) => null;
    }
}

namespace UnityEngine.Rendering
{
    public enum IndexFormat { UInt16, UInt32 }
    public enum BlendMode { Zero, One, SrcAlpha = 5, OneMinusSrcAlpha = 10 }
    public enum RenderQueue { AlphaTest = 2450, Transparent = 3000 }
    public abstract class RenderPipelineAsset : Object { public virtual Material defaultMaterial => null; }
    public static class GraphicsSettings { public static RenderPipelineAsset currentRenderPipeline => null; }
}

namespace UnityEngine.SceneManagement
{
    public struct Scene
    {
        public string name { get; set; }
        public string path => "";
        public bool isLoaded => false;
        public bool IsValid() => false;
        public GameObject[] GetRootGameObjects() => null;
        public static bool operator ==(Scene a, Scene b) => true;
        public static bool operator !=(Scene a, Scene b) => false;
    }
    public static class SceneManager
    {
        public static Scene GetActiveScene() => default;
        public static void MoveGameObjectToScene(GameObject o, Scene scene) { }
    }
}

namespace UnityEditor
{
    using UnityEngine;
    using Object = UnityEngine.Object;

    [AttributeUsage(AttributeTargets.Method)]
    public sealed class MenuItem : Attribute
    {
        public MenuItem(string path) { }
        public MenuItem(string path, bool isValidateFunction) { }
    }
    public class InitializeOnLoadAttribute : Attribute { }
    public static class EditorApplication
    {
        public delegate void CallbackFunction();
        public static CallbackFunction update, delayCall;
        public static double timeSinceStartup => 0;
        public static bool isPlayingOrWillChangePlaymode => false;
        public static bool isCompiling => false;
    }
    public struct ObjectChangeEventStream { }
    public static class ObjectChangeEvents
    {
        public delegate void ObjectChangeEventsHandler(ref ObjectChangeEventStream stream);
        public static event ObjectChangeEventsHandler changesPublished;
    }
    public static class SessionState
    {
        public static bool GetBool(string key, bool usual) => usual;
        public static void SetBool(string key, bool value) { }
    }
    public static class Selection { public static Object activeObject { get; set; } }
    public class Undo
    {
        public delegate void UndoRedoCallback();
        public static UndoRedoCallback undoRedoPerformed;
        public static void RecordObject(Object o, string name) { }
        public static void RegisterCompleteObjectUndo(Object o, string name) { }
        public static void RegisterCreatedObjectUndo(Object o, string name) { }
        public static void SetTransformParent(Transform t, Transform parent, bool worldPositionStays, string name) { }
        public static void DestroyObjectImmediate(Object o) { }
        public static Component AddComponent(GameObject o, Type type) => null;
        public static T AddComponent<T>(GameObject o) where T : Component => null;
        public static void IncrementCurrentGroup() { }
        public static int GetCurrentGroup() => 0;
        public static void SetCurrentGroupName(string name) { }
        public static void CollapseUndoOperations(int group) { }
        public static void PerformUndo() { }
        public static void PerformRedo() { }
    }
    public static class EditorUtility
    {
        public static void SetDirty(Object o) { }
        public static int GetDirtyCount(Object o) => 0;
        public static void CopySerialized(Object from, Object to) { }
        public static string SaveFilePanel(string title, string folder, string name, string extension) => "";
    }
    public class AssetDatabase
    {
        public static string GetAssetPath(Object o) => "";
        public static bool IsMainAsset(Object o) => false;
        public static bool IsValidFolder(string path) => false;
        public static void Refresh() { }
        public static void SaveAssets() { }
        public static void CreateAsset(Object o, string path) { }
        public static void ImportAsset(string path) { }
        public static bool DeleteAsset(string path) => false;
        public static string GenerateUniqueAssetPath(string path) => path;
        public static T LoadAssetAtPath<T>(string path) where T : Object => null;
        public static T GetBuiltinExtraResource<T>(string path) where T : Object => null;
        public static Hash128 GetAssetDependencyHash(string path) => default;
    }
    public class AssetImporter : Object
    {
        public static AssetImporter GetAtPath(string path) => null;
        public void SaveAndReimport() { }
    }
    public enum TextureImporterType { Default, NormalMap }
    public sealed class TextureImporter : AssetImporter
    {
        public TextureImporterType textureType { get; set; }
        public bool sRGBTexture { get; set; }
    }
    public static class PrefabUtility
    {
        public static bool IsPartOfPrefabInstance(Object o) => false;
        public static bool IsOutermostPrefabInstanceRoot(GameObject o) => false;
        public static bool IsAddedGameObjectOverride(GameObject o) => false;
        public static GameObject SaveAsPrefabAsset(GameObject o, string path) => null;
    }
    public struct EditorCurveBinding
    {
        public string path, propertyName;
        public Type type { get; set; }
        public static EditorCurveBinding FloatCurve(string path, Type type, string name) => default;
    }
    public class AnimationClipSettings { public bool loopTime { get; set; } }
    public class AnimationUtility
    {
        public static AnimationClip[] GetAnimationClips(GameObject o) => null;
        public static EditorCurveBinding[] GetCurveBindings(AnimationClip clip) => null;
        public static AnimationCurve GetEditorCurve(AnimationClip clip, EditorCurveBinding binding) => null;
        public static void SetEditorCurve(AnimationClip clip, EditorCurveBinding binding, AnimationCurve curve) { }
        public static string CalculateTransformPath(Transform t, Transform root) => "";
        public static AnimationClipSettings GetAnimationClipSettings(AnimationClip clip) => null;
        public static void SetAnimationClipSettings(AnimationClip clip, AnimationClipSettings settings) { }
    }
    public enum MessageType { None, Info, Warning, Error }
    public class EditorWindow : Object
    {
        public static T GetWindow<T>(string title) where T : EditorWindow => null;
        public void Repaint() { }
    }
    public class EditorStyles { public static GUIStyle boldLabel => null; public static GUIStyle wordWrappedLabel => null; }
    public class EditorGUI { public class DisabledScope : IDisposable { public DisabledScope(bool isDisabled) { } public void Dispose() { } } }
    public class EditorGUILayout
    {
        public class HorizontalScope : IDisposable { public HorizontalScope(params GUILayoutOption[] options) { } public void Dispose() { } }
        public static Vector2 BeginScrollView(Vector2 position, params GUILayoutOption[] options) => position;
        public static void EndScrollView() { }
        public static void LabelField(string label, string text, params GUILayoutOption[] options) { }
        public static void LabelField(string label, GUIStyle style, params GUILayoutOption[] options) { }
        public static void Space() { }
        public static bool ToggleLeft(GUIContent label, bool value, params GUILayoutOption[] options) => value;
        public static void HelpBox(string text, MessageType type) { }
    }
}

namespace NUnit.Framework
{
    public class TestAttribute : Attribute { }
    public class SetUpAttribute : Attribute { }
    public static class Assert
    {
        public static void IsTrue(bool isSo, string what = null) { }
        public static void IsFalse(bool isSo, string what = null) { }
        public static void IsNull(object o, string what = null) { }
        public static void IsNotNull(object o, string what = null) { }
        public static void AreEqual(object a, object b, string what = null) { }
        public static void AreEqual(double a, double b, double most, string what = null) { }
    }
}

namespace UnityEditor.Animations
{
    using UnityEngine;
    public sealed class AnimatorState : Object { public Motion motion { get; set; } }
    public sealed class AnimatorStateMachine : Object { public AnimatorState defaultState { get; set; } }
    public class AnimatorControllerLayer { public AnimatorStateMachine stateMachine { get; set; } }
    public sealed class AnimatorController : RuntimeAnimatorController
    {
        public AnimatorControllerLayer[] layers { get; set; }
        public AnimatorState AddMotion(Motion motion) => null;
        public static AnimatorController CreateAnimatorControllerAtPath(string path) => null;
    }
}

namespace UnityEditor.AssetImporters
{
    using UnityEngine;
    public class ScriptedImporterAttribute : Attribute { public ScriptedImporterAttribute(int version, string ext) { } }
    public abstract class ScriptedImporter : AssetImporter { public abstract void OnImportAsset(AssetImportContext context); }
    public class AssetImportContext
    {
        public string assetPath => "";
        public void AddObjectToAsset(string id, Object o) { }
        public void SetMainObject(Object o) { }
        public void LogImportWarning(string text, Object o = null) { }
        public void LogImportError(string text, Object o = null) { }
    }
}

namespace UnityEditor.SceneManagement
{
    using UnityEngine.SceneManagement;
    public enum NewSceneSetup { EmptyScene, DefaultGameObjects }
    public enum NewSceneMode { Single, Additive }
    public static class EditorSceneManager
    {
        public static Scene NewScene(NewSceneSetup setup, NewSceneMode mode) => default;
        public static bool MarkSceneDirty(Scene scene) => false;
        public static Scene NewPreviewScene() => default;
        public static bool ClosePreviewScene(Scene scene) => false;
    }
}
