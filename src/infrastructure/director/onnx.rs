//! Writes a small neural network as an ONNX file, for ONNX Runtime to run.

/// A message of the format ONNX files are in (protocol buffers).
#[derive(Default)]
struct Message(Vec<u8>);

impl Message {
    fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.0.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }

    fn int(&mut self, field: u64, value: i64) -> &mut Self {
        self.varint(field << 3);
        self.varint(value as u64);
        self
    }

    fn bytes(&mut self, field: u64, bytes: &[u8]) -> &mut Self {
        self.varint(field << 3 | 2);
        self.varint(bytes.len() as u64);
        self.0.extend_from_slice(bytes);
        self
    }

    fn text(&mut self, field: u64, text: &str) -> &mut Self {
        self.bytes(field, text.as_bytes())
    }
}

/// What a step of a network is told besides its inputs.
pub enum Setting<'a> {
    One(i64),
    Many(&'a [i64]),
    Text(&'a str),
}

/// A network being put together. Each step gives one output, named after it.
#[derive(Default)]
pub struct Network {
    graph: Message,
    steps: usize,
}

const FLOAT: i64 = 1;
const INT64: i64 = 7;

impl Network {
    /// Numbers that are part of the network. Returns their name.
    pub fn weights(&mut self, shape: &[usize], values: &[f32]) -> String {
        debug_assert_eq!(shape.iter().product::<usize>(), values.len());
        let raw: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let shape: Vec<i64> = shape.iter().map(|size| *size as i64).collect();
        self.constant(&shape, FLOAT, &raw)
    }

    /// Whole numbers, such as a shape.
    pub fn sizes(&mut self, values: &[i64]) -> String {
        let raw: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.constant(&[values.len() as i64], INT64, &raw)
    }

    fn constant(&mut self, shape: &[i64], kind: i64, raw: &[u8]) -> String {
        self.steps += 1;
        let name = format!("w{}", self.steps);
        let mut tensor = Message::default();
        for size in shape {
            tensor.int(1, *size);
        }
        tensor.int(2, kind).text(8, &name).bytes(9, raw);
        self.graph.bytes(5, &tensor.0);
        name
    }

    /// Adds a step and returns the name of its output. An input without a
    /// name is one the step does without.
    pub fn step(&mut self, kind: &str, inputs: &[&str], settings: &[(&str, Setting)]) -> String {
        self.steps += 1;
        let name = format!("s{}", self.steps);
        self.named(kind, inputs, settings, &name);
        name
    }

    /// A step whose output is one of the network's.
    pub fn named(&mut self, kind: &str, inputs: &[&str], settings: &[(&str, Setting)], name: &str) {
        let mut node = Message::default();
        for input in inputs {
            node.text(1, input);
        }
        node.text(2, name).text(3, name).text(4, kind);
        for (setting, value) in settings {
            let mut attribute = Message::default();
            attribute.text(1, setting);
            match value {
                Setting::One(value) => attribute.int(3, *value).int(20, 2),
                Setting::Text(value) => attribute.text(4, value).int(20, 3),
                Setting::Many(values) => {
                    for value in *values {
                        attribute.int(8, *value);
                    }
                    attribute.int(20, 7)
                }
            };
            node.bytes(5, &attribute.0);
        }
        self.graph.bytes(1, &node.0);
    }

    /// The finished file. A size that isn't given may be any.
    pub fn finish(
        mut self,
        name: &str,
        inputs: &[(&str, &[Option<i64>])],
        outputs: &[(&str, &[Option<i64>])],
    ) -> Vec<u8> {
        self.graph.text(2, name);
        for (field, values) in [(11, inputs), (12, outputs)] {
            for (name, sizes) in values {
                let mut shape = Message::default();
                for (at, size) in sizes.iter().enumerate() {
                    let mut dimension = Message::default();
                    match size {
                        Some(size) => dimension.int(1, *size),
                        None => dimension.text(2, &format!("{name}_{at}")),
                    };
                    shape.bytes(1, &dimension.0);
                }
                let (mut tensor, mut kind) = (Message::default(), Message::default());
                tensor.int(1, FLOAT).bytes(2, &shape.0);
                kind.bytes(1, &tensor.0);
                let mut value = Message::default();
                value.text(1, name).bytes(2, &kind.0);
                self.graph.bytes(field, &value.0);
            }
        }
        let (mut operators, mut model) = (Message::default(), Message::default());
        operators.text(1, "").int(2, 14);
        model
            .int(1, 8)
            .text(2, "cliptera")
            .bytes(7, &self.graph.0)
            .bytes(8, &operators.0);
        model.0
    }
}
