let angle = 0.0;

fn on_fixed_update(dt) {
    this.angle = (this.angle + 120.0 * dt) % 360.0;
    entity.set_rotation(vec3(90, this.angle, 0));
}
