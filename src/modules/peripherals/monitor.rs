use crate::utils::FastMap;

pub fn collect() -> Option<(String, FastMap<String, String>)> {
    super::super::hardware::display::collect()
}
