//! A stand-in for the model, at the boundary of the contract.

use std::path::Path;

/// The tags the model knows.
const OUTPUTS: usize = 10_861;

pub struct Model;

impl Model {
    pub fn open(path: &Path) -> std::io::Result<Model> {
        std::fs::metadata(path).map(|_| Model)
    }

    /// The scores for a picture of 448 by 448 RGB pixels.
    pub fn scores(&self, _picture: &[u8], _threads: usize) -> Vec<f32> {
        vec![0.0; OUTPUTS]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stand_in_opens_a_file_that_is_there() {
        assert!(Model::open(Path::new("nowhere/model.onnx")).is_err());
        let file = tempfile::NamedTempFile::new().unwrap();
        let model = Model::open(file.path()).unwrap();
        assert_eq!(model.scores(&[], 1).len(), OUTPUTS);
    }
}
