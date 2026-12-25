//! The sound thread without a sound device: it goes on by the clock.
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use synth::audio::Player;
use synth::engine::Engine;
use synth::looper::Looper;
use synth::store;
use synth::types::{Input, Sound, View};

/// Looks until `done`, two seconds at most.
fn look(player: &mut Player, done: impl Fn(&View, &[f32; 2048]) -> bool) -> View {
    let (mut view, mut wave) = (View::default(), [0.0; 2048]);
    for _ in 0..1000 {
        player.look(&mut view, &mut wave);
        if done(&view, &wave) {
            return view;
        }
        thread::sleep(Duration::from_millis(2));
    }
    panic!("not in two seconds: {view:?}");
}

#[test]
fn it_plays_by_the_clock_and_saves() {
    let tests = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let dir = (0..).map(|n| tests.join(format!("audio-{n}"))).find(|dir| std::fs::create_dir(dir).is_ok()).unwrap();
    let mut player = Player::start(Looper::new(Sound::default(), Vec::new()), Engine::new(), dir.clone());
    assert!(!player.behind());
    assert!(!look(&mut player, |_, _| true).sounding);

    player.send(Input::Press { finger: 0, pad: 4 });
    assert!(player.behind());
    let view = look(&mut player, |view, wave| view.pressed == 1 << 4 && wave.iter().any(|x| x.abs() > 0.01));
    assert!(view.sounding && !player.behind());
    player.send(Input::Lift { finger: 0 });
    look(&mut player, |view, _| view.pressed == 0);

    player.send(Input::Loop);
    player.send(Input::Press { finger: 0, pad: 0 });
    thread::sleep(Duration::from_millis(500));
    player.send(Input::Loop);
    player.send(Input::Lift { finger: 0 });
    let first = look(&mut player, |view, _| view.cycle > 0.0).cycle;
    let started = Instant::now();
    let last = look(&mut player, |view, _| view.cycle > first + 0.6).cycle;
    // a pass of the loop takes as long as the pad was held
    let expected = started.elapsed().as_secs_f32() / 0.5;
    assert!((last - first - expected).abs() < 0.15, "{first} to {last}, not {expected} more");

    player.send(Input::NextKey);
    player.finish();
    assert_eq!(store::load(&dir).0.key, 7);
}
