//! Skyline packing of chart rectangles into the unit square.

use glam::Vec2;

use super::chart::Chart;

/// Scales and moves the charts into the unit square with equal texel density.
pub fn pack(charts: &mut [Chart], margin: f32) {
    let sizes: Vec<Vec2> = charts.iter().map(Chart::size).collect();
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    // Tall charts first; equal ones stay in order, so results are reproducible.
    order.sort_by(|&a, &b| {
        sizes[b].y.total_cmp(&sizes[a].y).then(sizes[b].x.total_cmp(&sizes[a].x))
    });
    let area: f32 = sizes.iter().map(|s| s.x * s.y).sum();
    let longest = sizes.iter().map(|s| s.max_element()).fold(0.0, f32::max);
    if longest <= 0.0 {
        return;
    }
    // With very many charts the wanted margin alone could fill the square.
    let margin = margin.min(0.25 / (charts.len() as f32).sqrt());

    let place = |scale: f32| skyline(&order, |i| sizes[i] * scale + margin);
    // The largest scale that could possibly fit, then a search for one that does.
    let mut high = ((1.0 - margin) / longest).min(area.max(f32::MIN_POSITIVE).sqrt().recip());
    let mut low = 0.0;
    let mut best = None;
    let mut next = high;
    for _ in 0..16 {
        match place(next) {
            Some(corners) => {
                best = Some((next, corners));
                low = next;
            }
            None => high = next,
        }
        if high - low < high * 0.002 {
            break;
        }
        next = (low + high) * 0.5;
    }
    let Some((scale, corners)) = best else { return };
    for (chart, corner) in charts.iter_mut().zip(corners) {
        for uv in &mut chart.uvs {
            *uv = (*uv * scale + corner + margin * 0.5).clamp(Vec2::ZERO, Vec2::ONE);
        }
    }
}

/// Places every rectangle as low as possible, then as far left as possible. Returns the lower
/// left corners, or `None` if they do not all fit.
fn skyline(order: &[usize], size: impl Fn(usize) -> Vec2) -> Option<Vec<Vec2>> {
    let mut corners = vec![Vec2::ZERO; order.len()];
    // Steps of the outline from left to right: start and height.
    let mut line = vec![(0.0f32, 0.0f32)];
    for &i in order {
        let size = size(i);
        let mut best: Option<(f32, usize)> = None;
        for start in 0..line.len() {
            let right = line[start].0 + size.x;
            if right > 1.0 + 1e-6 {
                break;
            }
            let height = line[start..]
                .iter()
                .take_while(|step| step.0 < right - 1e-7)
                .fold(0.0, |top: f32, step| top.max(step.1));
            if height + size.y <= 1.0 + 1e-6 && best.is_none_or(|(lowest, _)| height < lowest) {
                best = Some((height, start));
            }
        }
        let (height, start) = best?;
        let left = line[start].0;
        corners[i] = Vec2::new(left, height);
        let right = left + size.x;
        // The last step that is covered continues to the right of the new rectangle.
        let end = start + line[start..].iter().take_while(|step| step.0 < right - 1e-7).count();
        let rest = line[end - 1].1;
        let next = line.get(end).map_or(1.0, |step| step.0);
        line.splice(start..end, [(left, height + size.y)]);
        if next > right + 1e-7 {
            line.insert(start + 1, (right, rest));
        }
    }
    Some(corners)
}
