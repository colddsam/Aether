// Walk with W, A, S and D or the arrow keys, jump with Space.
let speed = 5.0;
let jump = 5.5;
let score = 0;

fn on_fixed_update(dt) {
    let go = vec3(input.axis("horizontal"), 0, -input.axis("vertical"));
    let velocity = go.normalize() * this.speed;
    if input.is_key_down("space") && entity.is_grounded() {
        velocity.y = this.jump;
        audio.play_synth("jump", entity.get_position());
    }
    entity.walk(velocity);
    if entity.get_position().y < -10.0 {
        log.info("Fell off. Back to the start!");
        entity.set_position(vec3(0, 1, 5));
    }
}

fn on_collision_enter(hit) {
    if hit.other.exists() && hit.other.name.starts_with("Coin") {
        this.score += 1;
        audio.play_synth("pickup", hit.point);
        scene.despawn(hit.other);
        log.info(`Coin ${this.score} of 5`);
        if this.score == 5 {
            log.info("All coins found!");
            for i in 0..20 {
                scene.spawn(#{ mesh: "sphere", scale: 0.3, body: #{ restitution: 0.7 },
                    position: vec3(random(-3, 3), random(5, 9), random(-3, 3)),
                    color: vec3(random(0.2, 1), random(0.2, 1), random(0.2, 1)) });
            }
        }
    }
}
