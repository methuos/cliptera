//! Reads the weights of a model from the file its authors trained it into: a
//! zip that holds the numbers as they are, and a pickle that names them. Only
//! what such a file of plain weights uses is understood, nothing in it is run.

use std::collections::HashMap;

/// One set of weights, row by row.
#[derive(Debug, Clone, PartialEq)]
pub struct Weights {
    pub shape: Vec<usize>,
    pub values: Vec<f32>,
}

#[derive(Debug, Clone)]
enum Value {
    Mark,
    Int(i64),
    Text(String),
    /// A class or function, by its name.
    Named(String),
    Tuple(Vec<Value>),
    Storage {
        key: String,
        floats: bool,
    },
    Tensor {
        key: String,
        floats: bool,
        offset: usize,
        shape: Vec<usize>,
        strides: Vec<usize>,
    },
    Dict(Vec<(Value, Value)>),
    Other,
}

const BROKEN: &str = "the weights can't be read";

fn number(bytes: &[u8], at: usize, length: usize) -> Result<usize, String> {
    let bytes = bytes.get(at..at + length).ok_or(BROKEN)?;
    Ok(bytes
        .iter()
        .rev()
        .fold(0, |whole, byte| whole << 8 | usize::from(*byte)))
}

/// The files in a zip that holds them as they are, by the last part of their
/// name.
fn stored(zip: &[u8]) -> Result<HashMap<String, &[u8]>, String> {
    let end = (0..zip.len().saturating_sub(21))
        .rev()
        .find(|at| zip[*at..].starts_with(b"PK\x05\x06"))
        .ok_or(BROKEN)?;
    let count = number(zip, end + 10, 2)?;
    let mut at = number(zip, end + 16, 4)?;
    let mut files = HashMap::new();
    for _ in 0..count {
        if zip.get(at..at + 4) != Some(b"PK\x01\x02") || number(zip, at + 10, 2)? != 0 {
            return Err(BROKEN.into());
        }
        let size = number(zip, at + 24, 4)?;
        let name_length = number(zip, at + 28, 2)?;
        let more = number(zip, at + 30, 2)? + number(zip, at + 32, 2)?;
        let local = number(zip, at + 42, 4)?;
        let name = zip.get(at + 46..at + 46 + name_length).ok_or(BROKEN)?;
        let name = String::from_utf8_lossy(name);
        let name = name.rsplit('/').next().unwrap_or_default().to_owned();
        let data = local + 30 + number(zip, local + 26, 2)? + number(zip, local + 28, 2)?;
        files.insert(name, zip.get(data..data + size).ok_or(BROKEN)?);
        at += 46 + name_length + more;
    }
    Ok(files)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    stack: Vec<Value>,
    memo: HashMap<usize, Value>,
}

impl Reader<'_> {
    fn number(&mut self, length: usize) -> Result<usize, String> {
        let number = number(self.bytes, self.at, length)?;
        self.at += length;
        Ok(number)
    }

    fn line(&mut self) -> Result<String, String> {
        let rest = self.bytes.get(self.at..).ok_or(BROKEN)?;
        let length = rest.iter().position(|b| *b == b'\n').ok_or(BROKEN)?;
        self.at += length + 1;
        Ok(String::from_utf8_lossy(&rest[..length]).into_owned())
    }

    fn pop(&mut self) -> Result<Value, String> {
        self.stack.pop().ok_or_else(|| BROKEN.into())
    }

    fn since_mark(&mut self) -> Result<Vec<Value>, String> {
        let mark = self.stack.iter().rposition(|v| matches!(v, Value::Mark));
        let mark = mark.ok_or(BROKEN)?;
        let values = self.stack.split_off(mark + 1);
        self.stack.pop();
        Ok(values)
    }

    fn tuple(&mut self, length: usize) -> Result<(), String> {
        let from = self.stack.len().checked_sub(length).ok_or(BROKEN)?;
        let values = self.stack.split_off(from);
        self.stack.push(Value::Tuple(values));
        Ok(())
    }

    fn fill(&mut self, values: Vec<Value>) -> Result<(), String> {
        // What is filled that isn't a dictionary is of no interest here.
        if let Some(Value::Dict(dict)) = self.stack.last_mut() {
            let mut values = values.into_iter();
            while let (Some(key), Some(value)) = (values.next(), values.next()) {
                dict.push((key, value));
            }
        }
        Ok(())
    }

    fn read(mut self) -> Result<Value, String> {
        loop {
            let code = self.number(1)? as u8;
            match code {
                // Which version it is, and the end.
                0x80 => self.at += 1,
                b'.' => return self.pop(),
                b'(' => self.stack.push(Value::Mark),
                b'c' => {
                    let (module, name) = (self.line()?, self.line()?);
                    self.stack.push(Value::Named(format!("{module}.{name}")));
                }
                b'q' | b'r' => {
                    let place = self.number(if code == b'q' { 1 } else { 4 })?;
                    let value = self.stack.last().ok_or(BROKEN)?.clone();
                    self.memo.insert(place, value);
                }
                b'h' | b'j' => {
                    let place = self.number(if code == b'h' { 1 } else { 4 })?;
                    let value = self.memo.get(&place).ok_or(BROKEN)?.clone();
                    self.stack.push(value);
                }
                b'X' => {
                    let length = self.number(4)?;
                    let text = self.bytes.get(self.at..self.at + length).ok_or(BROKEN)?;
                    self.at += length;
                    let text = String::from_utf8_lossy(text).into_owned();
                    self.stack.push(Value::Text(text));
                }
                b'K' | b'M' | b'J' => {
                    let length = match code {
                        b'K' => 1,
                        b'M' => 2,
                        _ => 4,
                    };
                    let number = self.number(length)?;
                    self.stack.push(Value::Int(number as i64));
                }
                b')' => self.stack.push(Value::Tuple(Vec::new())),
                b't' => {
                    let values = self.since_mark()?;
                    self.stack.push(Value::Tuple(values));
                }
                0x85..=0x87 => self.tuple(usize::from(code) - 0x84)?,
                b'}' => self.stack.push(Value::Dict(Vec::new())),
                b'N' | b']' | 0x88 | 0x89 => self.stack.push(Value::Other),
                b'u' => {
                    let values = self.since_mark()?;
                    self.fill(values)?;
                }
                b's' => {
                    let value = self.pop()?;
                    let key = self.pop()?;
                    self.fill(vec![key, value])?;
                }
                b'b' => drop(self.pop()?),
                b'Q' => {
                    let Value::Tuple(parts) = self.pop()? else {
                        return Err(BROKEN.into());
                    };
                    let [_, Value::Named(kind), Value::Text(key), ..] = &parts[..] else {
                        return Err(BROKEN.into());
                    };
                    self.stack.push(Value::Storage {
                        key: key.clone(),
                        floats: kind == "torch.FloatStorage",
                    });
                }
                b'R' => {
                    let (with, called) = (self.pop()?, self.pop()?);
                    self.stack.push(called_with(called, with)?);
                }
                _ => return Err(format!("{BROKEN} (0x{code:02x})")),
            }
        }
    }
}

fn called_with(called: Value, with: Value) -> Result<Value, String> {
    let (Value::Named(name), Value::Tuple(with)) = (called, with) else {
        return Err(BROKEN.into());
    };
    let sizes = |value: &Value| match value {
        Value::Tuple(values) => values
            .iter()
            .map(|v| match v {
                Value::Int(size) => usize::try_from(*size).map_err(|_| BROKEN.to_owned()),
                _ => Err(BROKEN.into()),
            })
            .collect::<Result<Vec<_>, _>>(),
        _ => Err(BROKEN.into()),
    };
    match (name.as_str(), &with[..]) {
        ("collections.OrderedDict", _) => Ok(Value::Dict(Vec::new())),
        (
            "torch._utils._rebuild_tensor_v2",
            [Value::Storage { key, floats }, Value::Int(offset), shape, strides, ..],
        ) => Ok(Value::Tensor {
            key: key.clone(),
            floats: *floats,
            offset: usize::try_from(*offset).map_err(|_| BROKEN)?,
            shape: sizes(shape)?,
            strides: sizes(strides)?,
        }),
        _ => Err(format!("{BROKEN} ({name})")),
    }
}

/// The weights in such a file, by their names. Those that aren't 32-bit
/// numbers, which only count training steps, are left out.
pub fn read(file: &[u8]) -> Result<HashMap<String, Weights>, String> {
    let files = stored(file)?;
    let reader = Reader {
        bytes: files.get("data.pkl").ok_or(BROKEN)?,
        at: 0,
        stack: Vec::new(),
        memo: HashMap::new(),
    };
    let Value::Dict(named) = reader.read()? else {
        return Err(BROKEN.into());
    };
    let mut weights = HashMap::new();
    for (name, value) in named {
        let (
            Value::Text(name),
            Value::Tensor {
                key,
                floats: true,
                offset,
                shape,
                strides,
            },
        ) = (name, value)
        else {
            continue;
        };
        let bytes = files.get(&key).ok_or(BROKEN)?;
        let numbers = bytes.as_chunks::<4>().0;
        let count = shape.iter().product();
        let mut values = Vec::with_capacity(count);
        let mut place = vec![0usize; shape.len()];
        for _ in 0..count {
            let steps = place.iter().zip(&strides).map(|(at, step)| at * step);
            let number = numbers.get(offset + steps.sum::<usize>()).ok_or(BROKEN)?;
            values.push(f32::from_le_bytes(*number));
            for (at, size) in place.iter_mut().zip(&shape).rev() {
                *at += 1;
                if *at < *size {
                    break;
                }
                *at = 0;
            }
        }
        weights.insert(name, Weights { shape, values });
    }
    Ok(weights)
}
