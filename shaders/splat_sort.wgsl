// A stable radix sort of pairs by the lowest 16 bits of their key, 4 bits at a time. Each
// round counts the digits in blocks of 256 pairs, adds the counts up to find where each block's
// pairs go, and moves them there. Works without subgroup operations, so also in browsers.

struct Step {
    pairs: u32,
    blocks: u32,
    // Lowest bit of the digit.
    shift: u32,
    // While adding up: where this level of sums starts, how many it has, and where the next
    // level starts, or 0 for the last level.
    first: u32,
    count: u32,
    next: u32,
}

@group(0) @binding(0) var<uniform> step: Step;
@group(0) @binding(1) var<storage, read> source: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read_write> destination: array<vec2<u32>>;
// By digit and then by block, followed by the sums over 256 of them, and so on.
@group(0) @binding(3) var<storage, read_write> counts: array<u32>;

const SIZE = 256u;

fn digit_of(key: u32) -> u32 {
    return (key >> step.shift) & 15u;
}

var<workgroup> tally: array<atomic<u32>, 16>;

@compute @workgroup_size(256)
fn count_digits(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) i: u32,
) {
    let index = group.x * SIZE + i;
    if index < step.pairs {
        atomicAdd(&tally[digit_of(source[index].x)], 1u);
    }
    workgroupBarrier();
    if i < 16u {
        counts[i * step.blocks + group.x] = atomicLoad(&tally[i]);
    }
}

var<workgroup> total: atomic<u32>;

@compute @workgroup_size(256)
fn add_up(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) i: u32,
) {
    let index = group.x * SIZE + i;
    if index < step.count {
        atomicAdd(&total, counts[step.first + index]);
    }
    workgroupBarrier();
    if i == 0u {
        counts[step.next + group.x] = atomicLoad(&total);
    }
}

var<workgroup> sums: array<u32, 256>;

// Replaces each count by the sum of all before it.
@compute @workgroup_size(256)
fn sum_before(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) i: u32,
) {
    let index = group.x * SIZE + i;
    var own = 0u;
    if index < step.count {
        own = counts[step.first + index];
    }
    sums[i] = own;
    workgroupBarrier();
    for (var half = 1u; half < SIZE; half *= 2u) {
        if (i & (2u * half - 1u)) == 2u * half - 1u {
            sums[i] += sums[i - half];
        }
        workgroupBarrier();
    }
    if i == SIZE - 1u {
        sums[i] = 0u;
    }
    workgroupBarrier();
    for (var half = SIZE / 2u; half > 0u; half /= 2u) {
        if (i & (2u * half - 1u)) == 2u * half - 1u {
            let left = sums[i - half];
            sums[i - half] = sums[i];
            sums[i] += left;
        }
        workgroupBarrier();
    }
    var before = 0u;
    if step.next > 0u {
        before = counts[step.next + group.x];
    }
    if index < step.count {
        counts[step.first + index] = before + sums[i];
    }
}

// For each digit, how many pairs before this one have it: 16 numbers of 8 bits.
var<workgroup> ranks: array<vec4<u32>, 256>;

@compute @workgroup_size(256)
fn move_pairs(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) i: u32,
) {
    let index = group.x * SIZE + i;
    var pair = vec2<u32>(0u);
    var one = vec4<u32>(0u);
    if index < step.pairs {
        pair = source[index];
        let digit = digit_of(pair.x);
        // DirectX 12 cannot assign to a component that is chosen while the shader runs.
        let component = vec4<u32>(digit / 4u) == vec4<u32>(0u, 1u, 2u, 3u);
        one = select(vec4<u32>(0u), vec4<u32>(1u << (digit % 4u * 8u)), component);
    }
    let digit = digit_of(pair.x);
    ranks[i] = one;
    workgroupBarrier();
    // Sums of 128 fit into 8 bits. The one over all 256 is not needed.
    for (var half = 1u; half < SIZE / 2u; half *= 2u) {
        if (i & (2u * half - 1u)) == 2u * half - 1u {
            ranks[i] += ranks[i - half];
        }
        workgroupBarrier();
    }
    if i == SIZE - 1u {
        ranks[i] = vec4<u32>(0u);
    }
    workgroupBarrier();
    for (var half = SIZE / 2u; half > 0u; half /= 2u) {
        if (i & (2u * half - 1u)) == 2u * half - 1u {
            let left = ranks[i - half];
            ranks[i - half] = ranks[i];
            ranks[i] += left;
        }
        workgroupBarrier();
    }
    if index < step.pairs {
        let rank = (ranks[i][digit / 4u] >> (digit % 4u * 8u)) & 255u;
        destination[counts[digit * step.blocks + group.x] + rank] = pair;
    }
}
