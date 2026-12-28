// Follows the player from behind and above.
let offset = vec3(0, 5, 8);

fn on_fixed_update(dt) {
    let player = scene.find("Player");
    if player == () { return; }
    let target = player.get_position() + this.offset;
    entity.set_position(lerp(entity.get_position(), target, 0.1));
    entity.look_at(player.get_position() + vec3(0, 0.5, 0));
}
