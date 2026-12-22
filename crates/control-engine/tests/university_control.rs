//! Independent examples, derivations and links in docs/validation/university-control.md.
use controlab_engine::{frequency_response, lgr, routh, state_space, time_response};
use serde_json::{Value, json};

fn near(v: &Value, expected: f64, tolerance: f64) {
    assert!(
        (v.as_f64().unwrap() - expected).abs() <= tolerance,
        "{v} != {expected}"
    );
}

#[test]
fn mit_1630_homework_2_stability_cross_checked_by_routh_and_nyquist() {
    // (open loop, monic D+N, open RHP count, closed RHP count, gain margin, phase margin)
    let cases = [
        (
            "60*(s/5+1)/(s*(s/0.4+1)*(s+1))",
            "s^3+1.4*s^2+5.2*s+24",
            0,
            2,
            Some(7. / 216.),
            -33.01077,
        ),
        (
            "30*(s+1)/((s+0.1)*(s-2)*(s+8))",
            "s^3+6.1*s^2+14.6*s+28.4",
            1,
            0,
            Some(0.6035294117647059),
            19.85068,
        ),
        (
            "0.1*(s+0.1)/((s+5)*(s^2+4))",
            "s^3+5*s^2+4.1*s+20.01",
            0,
            0,
            None,
            65.25750,
        ),
    ];
    for (g, characteristic, p, z, gain, phase) in cases {
        let result = frequency_response::analyze(&json!({"expr":g})).unwrap();
        let d = &result["details"];
        assert_eq!(d["nyquist"], json!({"P":p,"Z":z,"N":z-p}), "{g}");
        assert_eq!(d["stable"], z == 0, "{g}");
        near(&d["phase_margin_deg"], phase, 1e-4);
        if let Some(gain) = gain {
            near(&d["gain_margin"], gain, 1e-9);
        } else {
            // 2 rad/s is a pole, not a finite negative-real-axis crossing.
            assert_eq!(d["gain_margin"], "∞");
            assert!(d["phase_crossover_frequency"].is_null());
        }
        let r = routh::analyze(&json!({"expr":characteristic})).unwrap();
        assert_eq!(r["rhp_poles"], z, "{characteristic}");
        assert_eq!(r["verdict"], if z == 0 { "Estável" } else { "Instável" });
    }
}

#[test]
fn mit_root_locus_crosses_at_analytic_stability_limit() {
    let result = lgr::analyze(&json!({"expr":"60*(s/5+1)/(s*(s/0.4+1)*(s+1))"})).unwrap();
    let crossings = result["detalhes"]["jw_cruzamentos"].as_array().unwrap();
    // D+KN = s³ + 1.4s² + (0.4+4.8K)s + 24K. At the boundary 1.4ω²=24K.
    for sign in [-1., 1.] {
        let pole = crossings
            .iter()
            .find(|c| c["w"].as_f64().unwrap() * sign > 0.)
            .unwrap();
        near(&pole["w"], sign * 5f64.sqrt() / 3., 5.1e-5);
        near(&pole["K"], 7. / 216., 5.1e-5);
    }
}

#[test]
fn mit_filtered_plant_margins_are_independent_of_display_range() {
    let r = frequency_response::analyze(
        &json!({"expr":"(10*s+1)/((s+1)*(s/3.16+1)^2*(s/10+1))","omega_min":0.1,"omega_max":1.}),
    )
    .unwrap();
    let d = &r["details"];
    near(&d["gain_margin"], 1.33264863, 1e-6);
    near(&d["phase_margin_deg"], 9.307005, 1e-4);
    near(&d["phase_crossover_frequency"], 9.3178763, 1e-5);
    near(&d["gain_crossover_frequency"], 8.1713672, 1e-5);
}

#[test]
fn michigan_dc_motor_state_feedback_and_transient() {
    let result = state_space::analyze(&json!({
        "A":[[-10,1],[-0.02,-2]],"B":[[0],[2]],"C":[[1,0]],"D":0,
        "desired_poles":["-5+1j","-5-1j"]
    }))
    .unwrap();
    let d = &result["details"];
    assert_eq!(d["controllability_rank"], 2);
    assert_eq!(d["observability_rank"], 2);
    near(&d["state_feedback_gain"][0][0], 12.99, 1e-10);
    near(&d["state_feedback_gain"][0][1], -1., 1e-10);
    assert_eq!(d["transfer_function"]["numerator"], json!([2.]));
    assert_eq!(
        d["transfer_function"]["denominator"],
        json!([1., 12., 20.02])
    );
    let r =
        time_response::analyze(&json!({"expr":"2/(s^2+12*s+20.02)","points":4000,"final_time":10}))
            .unwrap();
    let step = &r["details"]["step"];
    near(&step["final_value"], 2. / 20.02, 1e-12);
    near(&step["overshoot_percent"], 0., 1e-9);
    near(&step["rise_time"], 1.13505728, 0.0026);
    near(&step["settling_time"], 2.06520057, 0.0026);
}
