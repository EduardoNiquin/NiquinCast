//! The tests that need more than a processor, in groups that need the same.
//!
//! They are `#[ignore]`d, so that no gate runs them. Every one of them must
//! be in one group, which `cargo xtask arch` checks: a test that is in none
//! would be run by nobody.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use clap::builder::PossibleValue;

use crate::architecture::layers_with_features;
use crate::gates::MEMORY_LIMIT;
use crate::pipeline::{Action, Need, Step};
use crate::sources::ignored_tests;
use crate::{cargo, process};

/// How long a group may take, with a first build of the release profile.
const TIME_LIMIT: Duration = Duration::from_mins(30);

const REMAKES_THE_STREAMS: &str =
    "backend::nvenc::tests::the_streams_that_decoders_are_tested_with_are_made";

const WRITES_THE_TABLE: &str =
    "backend::nvenc::tests::quality::the_quality_of_a_picture_in_heavy_motion_is_written_down";

const WRITES_THE_TABLE_OF_RATES: &str =
    "backend::nvenc::tests::quality::the_quality_at_higher_rates_is_written_down";

const TABLE: Need = Need {
    is_met: |_| is_set("CAST_QUALITY_TABLE"),
    missing: "CAST_QUALITY_TABLE names no file to write to",
};

const NODE: Need = Need {
    is_met: |_| is_set("CAST_PIPEWIRE_NODE"),
    missing: "CAST_PIPEWIRE_NODE names no node, by its id in `pw-cli ls Node`",
};

const GROUPS: [Group; 14] = [
    Group {
        name: "nvidia",
        about: "NVENC, NVDEC and CUDA, on an NVIDIA card",
        tests: &[
            "backend::nvenc::tests::",
            "backend::nvdec::tests::",
            "backend::pipewire::card::tests::",
            "backend::sdl3::cuda::tests::",
        ],
        except: &[
            WRITES_THE_TABLE,
            WRITES_THE_TABLE_OF_RATES,
            REMAKES_THE_STREAMS,
        ],
        only_named: None,
        need: Some(Need {
            is_met: |_| answers(Command::new("nvidia-smi").arg("-L")),
            missing: "no NVIDIA card answers",
        }),
    },
    Group {
        name: "direct3d",
        about: "Media Foundation and Direct3D 11, on a graphics card of Windows",
        tests: &[
            "backend::mediafoundation::tests::",
            "backend::dxgi::card::tests::",
        ],
        except: &[],
        only_named: None,
        need: None,
    },
    Group {
        name: "wayland",
        about: "A window in a compositor that the test starts, without a display",
        tests: &["backend::sdl3::wayland::tests::"],
        except: &[],
        only_named: None,
        need: Some(Need {
            is_met: |_| answers(Command::new("kwin_wayland").arg("--version")),
            missing: "there is no kwin_wayland",
        }),
    },
    Group {
        name: "pipewire",
        about: "A desktop that the test plays itself, in a session with PipeWire",
        tests: &[
            "backend::pipewire::tests::a_pointer_comes_beside_the_pictures_and_is_none",
            "backend::pipewire::tests::a_desktop_is_asked_for_as_many_pictures_as_are_seen",
        ],
        except: &[],
        only_named: None,
        need: Some(Need {
            is_met: |_| answers(Command::new("pw-cli").args(["info", "0"])),
            missing: "no PipeWire answers",
        }),
    },
    Group {
        name: "node",
        about: "Pictures of the node of PipeWire that CAST_PIPEWIRE_NODE names",
        tests: &["backend::pipewire::tests::frames_arrive_from_a_node_of_pipewire"],
        except: &[],
        only_named: None,
        need: Some(NODE),
    },
    Group {
        name: "node-on-card",
        about: "The same of a node that lends DMA-BUFs, onto an NVIDIA card",
        tests: &["backend::pipewire::tests::frames_arrive_on_the_card_from_a_node"],
        except: &[],
        // One that lends none, which will do for the group above, would fail
        // this one.
        only_named: Some("only by name: needs a node that lends DMA-BUFs"),
        need: Some(NODE),
    },
    Group {
        name: "screen",
        about: "Captures the screen of the desktop, on Windows",
        tests: &["backend::dxgi::capturer::tests::"],
        except: &[],
        only_named: Some("only by name: looks at the desktop"),
        need: None,
    },
    Group {
        name: "sound-playing",
        about: "Listens to the output for sound, on which something has to play",
        tests: &["::what_is_played_is_heard_without_a_gap"],
        except: &[],
        only_named: Some("only by name: needs the speakers to play"),
        need: None,
    },
    Group {
        name: "sound-idle",
        about: "Listens to the output for sound, on which nothing may play, on Windows",
        tests: &["::an_idle_output_gives_a_moment_of_silence_and_then_nothing"],
        except: &[],
        only_named: Some("only by name: needs the speakers silent"),
        need: None,
    },
    Group {
        name: "desktop",
        about: "Clicks, scrolls and types on the desktop, where CAST_POINTER_TO says",
        tests: &["::this_desktop_is_clicked_and_typed_on"],
        except: &[],
        only_named: Some("only by name: clicks and types on the desktop"),
        need: Some(Need {
            is_met: |_| is_set("CAST_POINTER_TO"),
            missing: "CAST_POINTER_TO does not say where, as in 100,200",
        }),
    },
    Group {
        name: "gamepad",
        about: "Plugs in a gamepad through /dev/uinput, which the desktop notices",
        tests: &["backend::uinput::device::tests::"],
        except: &[],
        only_named: Some("only by name: plugs in a gamepad, which the desktop notices"),
        need: None,
    },
    Group {
        name: "quality",
        about: "Writes down how good a picture in heavy motion comes back from an NVIDIA card",
        tests: &[WRITES_THE_TABLE],
        except: &[],
        only_named: Some("only by name: takes minutes"),
        need: Some(TABLE),
    },
    Group {
        name: "rates",
        about: "Writes down what higher frame rates cost the picture on an NVIDIA card",
        tests: &[WRITES_THE_TABLE_OF_RATES],
        except: &[],
        only_named: Some("only by name: takes minutes"),
        need: Some(TABLE),
    },
    Group {
        name: "testdata",
        about: "Replaces the streams that decoders are tested with, on an NVIDIA card",
        tests: &[REMAKES_THE_STREAMS],
        except: &[],
        only_named: Some("only by name: writes into the source tree"),
        need: Some(Need {
            is_met: |_| is_set("CAST_REMAKE_TESTDATA"),
            missing: "CAST_REMAKE_TESTDATA is not set, without which nothing is written",
        }),
    },
];

/// Tests that need the same of a machine.
#[derive(Debug)]
struct Group {
    name: &'static str,
    /// What its tests do, and what they need for it.
    about: &'static str,
    /// Parts of the names of its tests, as a test program is told which to
    /// run. A name goes from the root of the crate.
    tests: &'static [&'static str],
    /// Parts of the names of tests that these take in, and that are not of
    /// the group.
    except: &'static [&'static str],
    /// Why the group runs only when it is named, if it does: whatever would
    /// surprise the person at the machine.
    only_named: Option<&'static str>,
    /// What can be asked for before the tests are even built.
    need: Option<Need>,
}

impl Group {
    /// Whether [`Self::step`] runs the ignored `test`.
    fn has(&self, test: &str) -> bool {
        let named = |parts: &[&str]| parts.iter().any(|part| test.contains(part));
        named(self.tests) && !named(self.except)
    }

    fn step(&self) -> Step {
        let (tests, except) = (self.tests, self.except);
        Step {
            name: self.name,
            time_limit: TIME_LIMIT,
            memory_limit: Some(MEMORY_LIMIT),
            need: self.need,
            action: Action::Tests(Box::new(move |root| {
                let mut command = cargo::command(root);
                command
                    // As the programs ship: in a debug build the tests of
                    // the encoders run out of time.
                    .args(["test", "--release", "--locked", "--no-fail-fast"])
                    // The same crates whatever the group, so that they are
                    // built once.
                    .args(cargo::packages(&layers_with_features(root)?))
                    .args(["--all-features", "--lib", "--", "--ignored"])
                    .args(tests)
                    .args(except.iter().flat_map(|test| ["--skip", test]));
                Ok(command)
            })),
        }
    }

    /// The step of a run that names no group.
    fn step_unnamed(&self) -> Step {
        let named = self.only_named.map(|reason| Need {
            is_met: |_| false,
            missing: reason,
        });
        Step {
            need: named.or(self.need),
            ..self.step()
        }
    }
}

/// The names of the groups, as the command line takes and explains them.
pub(crate) fn group_names() -> Vec<PossibleValue> {
    GROUPS
        .iter()
        .map(|group| PossibleValue::new(group.name).help(group.about))
        .collect()
}

/// The steps that run the groups `named`, or if none is, every group that
/// leaves the person at the machine alone. The others are then skipped, and
/// say why.
pub(crate) fn steps(named: &[String]) -> Vec<Step> {
    if named.is_empty() {
        return GROUPS.iter().map(Group::step_unnamed).collect();
    }
    GROUPS
        .iter()
        .filter(|group| named.iter().any(|name| name == group.name))
        .map(Group::step)
        .collect()
}

/// Returns one line for every ignored test of the product, in the workspace
/// at `root`, that is not in exactly one group.
pub(crate) fn check(root: &Path) -> anyhow::Result<Vec<String>> {
    let problems = ignored_tests(root)?.into_iter().filter_map(|test| {
        let problem = problem_with(&test.name)?;
        Some(format!(
            "{}:{}: {problem}",
            test.location.display(),
            test.line
        ))
    });
    Ok(problems.collect())
}

/// What is wrong with the groups that the ignored `test` is in.
fn problem_with(test: &str) -> Option<String> {
    let groups: Vec<&str> = GROUPS
        .iter()
        .filter(|group| group.has(test))
        .map(|group| group.name)
        .collect();
    match groups[..] {
        [_] => None,
        [] => Some(format!(
            "`{test}` is ignored, and in no group of `cargo xtask hardware`"
        )),
        _ => Some(format!(
            "`{test}` is in several groups of `cargo xtask hardware`: {}",
            groups.join(", ")
        )),
    }
}

/// Whether the program `command` is there and has no complaint.
fn answers(command: &mut Command) -> bool {
    process::answer(command).is_ok_and(|output| output.status.success())
}

fn is_set(variable: &str) -> bool {
    std::env::var_os(variable).is_some_and(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The groups that may run without being named, by a list kept apart
    /// from the table: moving one in there takes a second look.
    const LEAVE_THE_PERSON_ALONE: [&str; 5] = ["nvidia", "direct3d", "wayland", "pipewire", "node"];

    fn root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
    }

    fn arguments(step: &Step) -> Vec<String> {
        let Action::Tests(command) = &step.action else {
            panic!("a group is made of tests");
        };
        let command = command(root()).unwrap();
        command
            .get_args()
            .map(|arg| arg.to_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn what_disturbs_the_person_at_the_machine_runs_only_when_it_is_named() {
        for (group, step) in GROUPS.iter().zip(steps(&[])) {
            assert_eq!(group.name, step.name);
            if LEAVE_THE_PERSON_ALONE.contains(&group.name) {
                continue;
            }
            let need = step.need.expect(group.name);
            assert!(!(need.is_met)(root()), "`{}` would run", group.name);
        }

        let named = steps(&["gamepad".to_owned()]);
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].name, "gamepad");
        assert!(named[0].need.is_none());
    }

    #[test]
    fn no_test_of_a_group_that_disturbs_is_run_by_one_that_does_not() {
        let disturbing = [
            "backend::libei::tests::this_desktop_is_clicked_and_typed_on",
            "backend::pipewire::tests::what_is_played_is_heard_without_a_gap",
            "backend::dxgi::capturer::tests::the_primary_display_is_captured_in_memory",
            "backend::uinput::device::tests::a_game_finds_a_pad",
            REMAKES_THE_STREAMS,
        ];
        for group in &GROUPS {
            let quiet = LEAVE_THE_PERSON_ALONE.contains(&group.name);
            for test in disturbing {
                assert!(!(quiet && group.has(test)), "`{}`: {test}", group.name);
            }
        }
    }

    #[test]
    fn a_test_program_is_told_what_the_group_is_made_of() {
        let steps = steps(&["nvidia".to_owned()]);

        let arguments = arguments(&steps[0]);

        let programs = arguments.iter().position(|arg| arg == "--").unwrap();
        assert!(arguments[..programs].contains(&"--release".to_owned()));
        assert!(arguments[..programs].contains(&"cast-codec".to_owned()));
        let told = &arguments[programs + 1..];
        assert_eq!(told[0], "--ignored");
        assert_eq!(told[1], "backend::nvenc::tests::");
        assert_eq!(told[told.len() - 2..], ["--skip", REMAKES_THE_STREAMS]);
    }

    #[test]
    fn an_ignored_test_is_in_one_group() {
        assert_eq!(problem_with("backend::nvenc::tests::a_new_one"), None);
        let none = problem_with("backend::vaapi::tests::a_card_encodes").unwrap();
        assert!(none.contains("in no group"), "{none}");
        let several = problem_with("backend::nvenc::tests::this_desktop_is_clicked_and_typed_on");
        let several = several.unwrap();
        assert!(several.contains("nvidia, desktop"), "{several}");
    }
}
