//! Small unsigned arbitrary-precision integers used by the software
//! floating-point implementation.

use core::cmp::Ordering;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Big {
    limbs: Vec<u64>,
}

impl Big {
    pub fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    pub fn from_u64(value: u64) -> Self {
        if value == 0 {
            Self::zero()
        } else {
            Self { limbs: vec![value] }
        }
    }

    pub fn from_u128(value: u128) -> Self {
        let low = value as u64;
        let high = (value >> 64) as u64;
        if high != 0 {
            Self {
                limbs: vec![low, high],
            }
        } else {
            Self::from_u64(low)
        }
    }

    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    pub fn bit_len(&self) -> u32 {
        match self.limbs.last() {
            Some(word) => (self.limbs.len() as u32 - 1) * 64 + (64 - word.leading_zeros()),
            None => 0,
        }
    }

    pub fn get_bit(&self, bit: u32) -> bool {
        let word = (bit / 64) as usize;
        self.limbs
            .get(word)
            .map(|value| value & (1u64 << (bit % 64)) != 0)
            .unwrap_or(false)
    }

    pub fn low_bits_nonzero(&self, count: u32) -> bool {
        if count == 0 {
            return false;
        }
        let full_words = (count / 64) as usize;
        for word in self.limbs.iter().take(full_words) {
            if *word != 0 {
                return true;
            }
        }
        let remainder = count % 64;
        if remainder != 0 {
            if let Some(word) = self.limbs.get(full_words) {
                if word & ((1u64 << remainder) - 1) != 0 {
                    return true;
                }
            }
        }
        false
    }

    pub fn to_u128(&self) -> u128 {
        let low = self.limbs.first().copied().unwrap_or(0) as u128;
        let high = self.limbs.get(1).copied().unwrap_or(0) as u128;
        low | (high << 64)
    }

    pub fn shr_u128(&self, shift: u32) -> u128 {
        let word_shift = (shift / 64) as usize;
        let bit_shift = shift % 64;
        let low = self.limbs.get(word_shift).copied().unwrap_or(0);
        let high = self.limbs.get(word_shift + 1).copied().unwrap_or(0);
        if bit_shift == 0 {
            u128::from(low) | (u128::from(high) << 64)
        } else {
            let next = self.limbs.get(word_shift + 2).copied().unwrap_or(0);
            (u128::from(low) >> bit_shift)
                | (u128::from(high) << (64 - bit_shift))
                | (u128::from(next) << (128 - bit_shift))
        }
    }

    pub fn shl_bits(&mut self, shift: u32) {
        if self.is_zero() || shift == 0 {
            return;
        }
        let word_shift = (shift / 64) as usize;
        let bit_shift = shift % 64;
        let old_len = self.limbs.len();
        let mut output = vec![0u64; old_len + word_shift + 1];
        for (index, value) in self.limbs.iter().enumerate() {
            if bit_shift == 0 {
                output[index + word_shift] = *value;
            } else {
                output[index + word_shift] |= value << bit_shift;
                output[index + word_shift + 1] |= value >> (64 - bit_shift);
            }
        }
        self.limbs = output;
        self.trim();
    }

    pub fn add_assign(&mut self, other: &Self) {
        if other.is_zero() {
            return;
        }
        if self.limbs.len() < other.limbs.len() {
            self.limbs.resize(other.limbs.len(), 0);
        }
        let mut carry = 0u128;
        for index in 0..self.limbs.len() {
            let rhs = other.limbs.get(index).copied().unwrap_or(0) as u128;
            let sum = self.limbs[index] as u128 + rhs + carry;
            self.limbs[index] = sum as u64;
            carry = sum >> 64;
        }
        if carry != 0 {
            self.limbs.push(carry as u64);
        }
    }

    /// Subtract `other` from `self`; the caller must guarantee `self >= other`.
    pub fn sub_assign(&mut self, other: &Self) {
        let mut borrow = 0u128;
        for index in 0..self.limbs.len() {
            let rhs = other.limbs.get(index).copied().unwrap_or(0) as u128 + borrow;
            let lhs = self.limbs[index] as u128;
            if lhs >= rhs {
                self.limbs[index] = (lhs - rhs) as u64;
                borrow = 0;
            } else {
                self.limbs[index] = (lhs + (1u128 << 64) - rhs) as u64;
                borrow = 1;
            }
        }
        self.trim();
    }

    pub fn multiply(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self::zero();
        }
        let mut output = vec![0u64; self.limbs.len() + other.limbs.len()];
        for (left_index, left) in self.limbs.iter().enumerate() {
            let mut carry = 0u128;
            for (right_index, right) in other.limbs.iter().enumerate() {
                let index = left_index + right_index;
                let value = output[index] as u128 + u128::from(*left) * u128::from(*right) + carry;
                output[index] = value as u64;
                carry = value >> 64;
            }
            let mut index = left_index + other.limbs.len();
            while carry != 0 && index < output.len() {
                let value = output[index] as u128 + carry;
                output[index] = value as u64;
                carry = value >> 64;
                index += 1;
            }
            debug_assert_eq!(carry, 0);
        }
        let mut result = Self { limbs: output };
        result.trim();
        result
    }

    pub fn cmp(&self, other: &Self) -> Ordering {
        match self.limbs.len().cmp(&other.limbs.len()) {
            Ordering::Equal => {
                for (left, right) in self.limbs.iter().rev().zip(other.limbs.iter().rev()) {
                    match left.cmp(right) {
                        Ordering::Equal => {}
                        ordering => return ordering,
                    }
                }
                Ordering::Equal
            }
            ordering => ordering,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_round_trips_large_values() {
        let mut value = Big::from_u128(0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF);
        value.add_assign(&Big::from_u64(1));
        assert_eq!(value.bit_len(), 129);
        assert_eq!(value.to_u128(), 0);
        assert_eq!(value.shr_u128(64), 1u128 << 64);
        value.sub_assign(&Big::from_u64(1));
        assert_eq!(value.bit_len(), 128);
        assert_eq!(value.to_u128(), u128::MAX);
    }

    #[test]
    fn shifting_and_multiplication_preserve_bits() {
        let value = Big::from_u128(0x1234_5678_9ABC_DEF0);
        let shifted = {
            let mut copy = value.clone();
            copy.shl_bits(100);
            copy
        };
        assert_eq!(shifted.bit_len(), value.bit_len() + 100);
        assert_eq!(shifted.shr_u128(100), value.to_u128());
        let product = Big::from_u64(u32::MAX as u64).multiply(&Big::from_u64(u32::MAX as u64));
        assert_eq!(product.to_u128(), (u32::MAX as u128) * (u32::MAX as u128));
    }
}
