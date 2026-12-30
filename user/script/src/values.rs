//! What values are when another kind is wanted, and what the signs between them do.
use alloc::format;
use alloc::vec::Vec;

use crate::code::{One, Two};
use crate::heap::*;
use crate::names;
use crate::run::{Engine, Got};
use crate::text::{Text, written};

/// A number to 32 bits, as `|` takes it.
pub fn whole(value: f64) -> i32 {
    let near = value as i32;
    if f64::from(near) == value {
        return near;
    }
    if !value.is_finite() {
        return 0;
    }
    let left = libm::fmod(libm::trunc(value), 4_294_967_296.0);
    left as i64 as i32
}

fn power(base: f64, by: f64) -> f64 {
    if by.is_nan() || (by.is_infinite() && base.abs() == 1.0) { f64::NAN } else { libm::pow(base, by) }
}

/// `===`
pub fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::Number(left), Value::Number(right)) => left == right,
        (Value::Text(left), Value::Text(right)) => left == right,
        (Value::Symbol(left), Value::Symbol(right)) => left == right,
        (Value::Object(left), Value::Object(right)) => left == right,
        _ => false,
    }
}

/// `Object.is`
pub fn is(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(left), Value::Number(right)) => left.to_bits() == right.to_bits() || (left.is_nan() && right.is_nan()),
        _ => same(left, right),
    }
}

impl Engine {
    pub fn truth(&self, value: &Value) -> bool {
        match value {
            Value::Undefined | Value::Empty | Value::Null => false,
            Value::Bool(value) => *value,
            Value::Number(value) => *value != 0.0 && !value.is_nan(),
            Value::Text(text) => !text.is_empty(),
            Value::Symbol(_) | Value::Object(_) => true,
        }
    }

    /// An object as something simpler, a text if that is wanted.
    pub fn simple(&mut self, value: &Value, wants: &str) -> Got<Value> {
        let Value::Object(object) = value else { return Ok(value.clone()) };
        let own = self.get(value, names::TO_PRIMITIVE)?;
        if !matches!(own, Value::Undefined | Value::Null) {
            let wants = self.words(wants);
            let made = self.call(&own, value.clone(), alloc::vec![wants])?;
            return if let Value::Object(_) = made { self.wrong("an object cannot be made simpler") } else { Ok(made) };
        }
        let text = wants == "string" || (wants == "default" && matches!(self.heap.object(*object).kind, Kind::Date(_)));
        for key in if text { [names::TO_STRING, names::VALUE_OF] } else { [names::VALUE_OF, names::TO_STRING] } {
            let function = self.get(value, key)?;
            if self.is_function(&function) {
                let made = self.call(&function, value.clone(), Vec::new())?;
                if !matches!(made, Value::Object(_)) {
                    return Ok(made);
                }
            }
        }
        self.wrong("an object cannot be made simpler")
    }

    pub fn number(&mut self, value: &Value) -> Got<f64> {
        Ok(match value {
            Value::Number(value) => *value,
            Value::Undefined | Value::Empty => f64::NAN,
            Value::Null => 0.0,
            Value::Bool(value) => f64::from(u8::from(*value)),
            Value::Text(text) => text.number(),
            Value::Symbol(_) => return self.wrong("a symbol is no number"),
            Value::Object(_) => {
                let simple = self.simple(value, "number")?;
                self.number(&simple)?
            }
        })
    }

    /// Without what is behind the point; nothing for what is no number.
    pub fn integer(&mut self, value: &Value) -> Got<f64> {
        let value = self.number(value)?;
        Ok(if value.is_nan() { 0.0 } else { libm::trunc(value) + 0.0 })
    }

    /// A place counted from the end if it is negative, up to `length`; `or` if there
    /// is none.
    pub fn place(&mut self, value: Option<&Value>, length: usize, or: usize) -> Got<usize> {
        let at = match value {
            None | Some(Value::Undefined) => return Ok(or),
            Some(value) => self.integer(value)?,
        };
        Ok(if at < 0.0 { (at + length as f64).max(0.0) } else { at.min(length as f64) } as usize)
    }

    pub fn text(&mut self, value: &Value) -> Got<Text> {
        Ok(match value {
            Value::Text(text) => text.clone(),
            Value::Undefined | Value::Empty => "undefined".into(),
            Value::Null => "null".into(),
            Value::Bool(value) => if *value { "true" } else { "false" }.into(),
            Value::Number(value) => {
                self.heap.taken += 24;
                written(*value).into()
            }
            Value::Symbol(_) => return self.wrong("a symbol is no text"),
            Value::Object(_) => {
                let simple = self.simple(value, "string")?;
                self.text(&simple)?
            }
        })
    }

    pub fn key(&mut self, value: &Value) -> Got<Key> {
        Ok(match value {
            Value::Symbol(key) => *key,
            Value::Number(at) if *at >= 0.0 && *at < f64::from(Key::MOST) && f64::from(*at as u32) == *at => Key::index(*at as u32),
            Value::Text(text) => self.names.key(text),
            Value::Object(_) => {
                let simple = self.simple(value, "string")?;
                self.key(&simple)?
            }
            value => {
                let text = self.text(value)?;
                self.names.key(&text)
            }
        })
    }

    pub fn to_object(&mut self, value: &Value) -> Got<Ref> {
        let parent = match value {
            Value::Object(object) => return Ok(*object),
            Value::Undefined | Value::Null | Value::Empty => return self.wrong("nothing is no object"),
            Value::Bool(_) => self.parents.bool,
            Value::Number(_) => self.parents.number,
            Value::Text(_) => self.parents.text,
            Value::Symbol(_) => self.parents.symbol,
        };
        Ok(self.heap.add(Object::new(Some(parent), Kind::Boxed(value.clone()))))
    }

    pub fn type_of(&self, value: &Value) -> &'static str {
        match value {
            Value::Undefined | Value::Empty => "undefined",
            Value::Null => "object",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::Text(_) => "string",
            Value::Symbol(_) => "symbol",
            Value::Object(object) => if self.heap.object(*object).can_be_called() { "function" } else { "object" },
        }
    }

    pub(crate) fn one(&mut self, one: One, value: Value) -> Got<Value> {
        Ok(match one {
            One::Neg => Value::Number(-self.number(&value)?),
            One::Number => Value::Number(self.number(&value)?),
            One::Not => Value::Bool(!self.truth(&value)),
            One::Flip => Value::Number((!whole(self.number(&value)?)).into()),
            One::TypeOf => Value::Text(self.type_of(&value).into()),
            One::Text => Value::Text(self.text(&value)?),
        })
    }

    pub(crate) fn two(&mut self, two: Two, left: Value, right: Value) -> Got<Value> {
        if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
            let (a, b) = (*a, *b);
            let number = match two {
                Two::Add => a + b,
                Two::Sub => a - b,
                Two::Mul => a * b,
                Two::Div => a / b,
                Two::Rem => libm::fmod(a, b),
                Two::Pow => power(a, b),
                Two::And => (whole(a) & whole(b)).into(),
                Two::Or => (whole(a) | whole(b)).into(),
                Two::Xor => (whole(a) ^ whole(b)).into(),
                Two::Shl => whole(a).wrapping_shl(whole(b) as u32).into(),
                Two::Shr => (whole(a) >> (whole(b) & 31)).into(),
                Two::Ushr => (whole(a) as u32 >> (whole(b) & 31)).into(),
                Two::Less => return Ok(Value::Bool(a < b)),
                Two::More => return Ok(Value::Bool(a > b)),
                Two::LessEq => return Ok(Value::Bool(a <= b)),
                Two::MoreEq => return Ok(Value::Bool(a >= b)),
                Two::Eq | Two::Same => return Ok(Value::Bool(a == b)),
                Two::Ne | Two::NotSame => return Ok(Value::Bool(a != b)),
                Two::In | Two::InstanceOf => return self.wrong("this needs an object"),
            };
            return Ok(Value::Number(number));
        }
        Ok(match two {
            Two::Add => {
                let (left, right) = (self.simple(&left, "default")?, self.simple(&right, "default")?);
                if !matches!(left, Value::Text(_)) && !matches!(right, Value::Text(_)) {
                    return Ok(Value::Number(self.number(&left)? + self.number(&right)?));
                }
                let (left, right) = (self.text(&left)?, self.text(&right)?);
                let all = left.join(&right);
                self.spend(all.len() / 64)?;
                let all = self.words(all);
                self.is_room()?;
                all
            }
            Two::Same => Value::Bool(same(&left, &right)),
            Two::NotSame => Value::Bool(!same(&left, &right)),
            Two::Eq => Value::Bool(self.alike(&left, &right)?),
            Two::Ne => Value::Bool(!self.alike(&left, &right)?),
            Two::Less | Two::More | Two::LessEq | Two::MoreEq => {
                let (left, right) = (self.simple(&left, "number")?, self.simple(&right, "number")?);
                if let (Value::Text(left), Value::Text(right)) = (&left, &right) {
                    return Ok(Value::Bool(match two {
                        Two::Less => left < right,
                        Two::More => left > right,
                        Two::LessEq => left <= right,
                        _ => left >= right,
                    }));
                }
                let (left, right) = (self.number(&left)?, self.number(&right)?);
                return self.two(two, Value::Number(left), Value::Number(right));
            }
            Two::In => {
                let Value::Object(object) = right else { return self.wrong("in needs an object") };
                let key = self.key(&left)?;
                Value::Bool(self.has(object, key)?)
            }
            Two::InstanceOf => Value::Bool(self.is_of(&left, &right)?),
            _ => {
                let (left, right) = (self.number(&left)?, self.number(&right)?);
                return self.two(two, Value::Number(left), Value::Number(right));
            }
        })
    }

    /// `==`
    fn alike(&mut self, left: &Value, right: &Value) -> Got<bool> {
        let nothing = |value: &Value| matches!(value, Value::Undefined | Value::Null);
        Ok(match (left, right) {
            (left, right) if nothing(left) || nothing(right) => nothing(left) && nothing(right),
            (Value::Object(_), Value::Object(_)) | (Value::Text(_), Value::Text(_)) | (Value::Symbol(_), Value::Symbol(_)) | (Value::Bool(_), Value::Bool(_)) => same(left, right),
            (Value::Object(_), Value::Bool(right)) => return self.alike(left, &Value::Number(f64::from(u8::from(*right)))),
            (Value::Bool(left), Value::Object(_)) => return self.alike(&Value::Number(f64::from(u8::from(*left))), right),
            (Value::Object(_), right) => {
                let left = self.simple(left, "default")?;
                return self.alike(&left, right);
            }
            (left, Value::Object(_)) => {
                let right = self.simple(right, "default")?;
                return self.alike(left, &right);
            }
            (Value::Symbol(_), _) | (_, Value::Symbol(_)) => false,
            (left, right) => self.number(left)? == self.number(right)?,
        })
    }

    /// `instanceof`
    pub fn is_of(&mut self, value: &Value, class: &Value) -> Got<bool> {
        let Value::Object(function) = class else { return self.wrong("instanceof needs a class") };
        let own = self.get(class, names::HAS_INSTANCE)?;
        if !matches!(own, Value::Undefined) {
            let is = self.call(&own, class.clone(), alloc::vec![value.clone()])?;
            return Ok(self.truth(&is));
        }
        if let Kind::Bound { of, .. } = self.heap.object(*function).kind {
            return self.is_of(value, &Value::Object(of));
        }
        if !self.is_function(class) {
            let what = self.told_of(class);
            return self.wrong(format!("instanceof needs a class, not {what}"));
        }
        let Value::Object(prototype) = self.get(class, names::PROTOTYPE)? else { return Ok(false) };
        let Value::Object(object) = value else { return Ok(false) };
        let mut object = *object;
        while let Kind::Proxy { target, .. } = self.heap.object(object).kind {
            object = target;
        }
        let mut at = self.heap.object(object).parent;
        while let Some(parent) = at {
            if parent == prototype {
                return Ok(true);
            }
            at = self.heap.object(parent).parent;
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::whole;

    #[test]
    fn numbers_of_32_bits() {
        for (value, is) in [(0.0, 0), (-1.0, -1), (4294967295.0, -1), (2147483648.0, i32::MIN), (1e10, 1410065408), (-1.9, -1), (f64::NAN, 0), (f64::INFINITY, 0), (1e300, 0), (-4294967297.0, -1)] {
            assert_eq!(whole(value), is, "{value}");
        }
    }
}
