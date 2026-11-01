//! `empty`: removes the skin (the client shows Steve/Alex).

use async_trait::async_trait;

use super::{ParameterType, SkinProvider};
use crate::error::SkinError;
use crate::property::Property;
use crate::value::{EMPTY_PROVIDER, SkinVariant};

pub struct EmptyProvider;

#[async_trait]
impl SkinProvider for EmptyProvider {
    fn name(&self) -> &'static str {
        EMPTY_PROVIDER
    }
    fn parameter_type(&self) -> ParameterType {
        ParameterType::Custom
    }
    fn argument_name(&self) -> &'static str {
        "placeholder"
    }
    fn has_variant_support(&self) -> bool {
        false
    }
    async fn fetch(&self, _argument: &str, _variant: Option<SkinVariant>) -> Result<Option<Property>, SkinError> {
        Ok(None)
    }
}
