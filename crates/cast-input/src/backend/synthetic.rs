//! Injector that moves no pointer and remembers where it was told to.
//!
//! It stands in for a real desktop in tests and CI.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use crate::{Injector, InputError, Point};

/// The places a [`SyntheticInjector`] remembers: the newest ones.
const MOST_REMEMBERED: usize = 1_024;

/// Remembers the places it is told to move the pointer to. A clone
/// remembers the same ones, so that a test can keep one and give the other
/// away.
#[derive(Debug, Clone, Default)]
pub struct SyntheticInjector {
    places: Arc<Mutex<VecDeque<Point>>>,
}

impl SyntheticInjector {
    /// The places the pointer was moved to, oldest first: the newest 1,024.
    #[must_use]
    pub fn places(&self) -> Vec<Point> {
        let places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        places.iter().copied().collect()
    }
}

impl Injector for SyntheticInjector {
    fn move_pointer(&mut self, place: Point) -> Result<(), InputError> {
        let mut places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        if places.len() == MOST_REMEMBERED {
            places.pop_front();
        }
        places.push_back(place);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clone_remembers_where_the_pointer_was_moved() {
        let kept = SyntheticInjector::default();
        let mut given: Box<dyn Injector> = Box::new(kept.clone());
        let places = [Point { x: 1.0, y: 2.0 }, Point { x: 3.5, y: 0.0 }];

        for place in places {
            given.move_pointer(place).unwrap();
        }

        assert_eq!(kept.places(), places);
    }

    #[test]
    fn the_oldest_places_are_forgotten() {
        let mut injector = SyntheticInjector::default();

        for x in 0..1_030_u16 {
            let place = Point {
                x: x.into(),
                y: 0.0,
            };
            injector.move_pointer(place).unwrap();
        }

        let places = injector.places();
        assert_eq!(places.len(), MOST_REMEMBERED);
        assert_eq!(places[0], Point { x: 6.0, y: 0.0 });
    }
}
