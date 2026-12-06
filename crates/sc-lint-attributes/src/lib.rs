//! The `#[sc_lint(...)]` attribute for source-level lint declarations.
//!
//! The attribute is a no-op: it validates its arguments with
//! `sc-lint-directives` and returns the item unchanged. The `sc-lint` analyzers
//! read the declarations from source.
//!
//! The primary product is the [`sc-lint`](https://crates.io/crates/sc-lint) CLI;
//! install it rather than this crate unless you are building on the library.
//! Documentation and source: <https://github.com/randlee/sc-lint>.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use sc_lint_directives::AttributeInput;
use syn::Result;

#[cfg(test)]
use sc_lint_directives::Directive;

fn expand_sc_lint(args: TokenStream2, item: TokenStream2) -> Result<TokenStream2> {
    let _parsed = syn::parse2::<AttributeInput>(args)?;
    Ok(item)
}

#[proc_macro_attribute]
pub fn sc_lint(args: TokenStream, item: TokenStream) -> TokenStream {
    let item_ts: TokenStream2 = item.clone().into();
    let args_ts: TokenStream2 = args.into();
    match expand_sc_lint(args_ts, item_ts) {
        Ok(expanded) => TokenStream::from(expanded),
        Err(error) => TokenStream::from(error.to_compile_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::AttributeInput;
    use super::Directive;
    use super::expand_sc_lint;
    use quote::quote;

    #[test]
    fn parses_boundary_allow_rule() {
        let parsed: AttributeInput =
            syn::parse2(quote!(boundary.allow("cycle.type_method_self_loop"))).unwrap();
        assert_eq!(
            parsed.directives,
            vec![Directive::Allow(vec![
                "cycle.type_method_self_loop".to_string()
            ])]
        );
    }

    #[test]
    fn parses_boundary_internal_only() {
        let parsed: AttributeInput = syn::parse2(quote!(boundary.internal_only)).unwrap();
        assert_eq!(parsed.directives, vec![Directive::InternalOnly]);
    }

    #[test]
    fn parses_boundary_forbid_external_impls() {
        let parsed: AttributeInput = syn::parse2(quote!(boundary.forbid_external_impls)).unwrap();
        assert_eq!(parsed.directives, vec![Directive::ForbidExternalImpls]);
    }

    #[test]
    fn parses_multiple_directives() {
        let parsed: AttributeInput = syn::parse2(quote!(
            boundary.internal_only,
            boundary.forbid_external_impls,
            boundary.allow("cycle.type_method_self_loop")
        ))
        .unwrap();
        assert_eq!(
            parsed.directives,
            vec![
                Directive::InternalOnly,
                Directive::ForbidExternalImpls,
                Directive::Allow(vec!["cycle.type_method_self_loop".to_string()]),
            ]
        );
    }

    #[test]
    fn rejects_unknown_boundary_directive() {
        let error = syn::parse2::<AttributeInput>(quote!(boundary.unknown)).unwrap_err();
        assert!(error.to_string().contains("unsupported boundary directive"));
    }

    #[test]
    fn expansion_is_noop_for_supported_directives() {
        let expanded = expand_sc_lint(
            quote!(
                boundary.internal_only,
                boundary.forbid_external_impls,
                boundary.allow("cycle.type_method_self_loop")
            ),
            quote!(
                pub struct Example;
            ),
        )
        .unwrap();
        assert_eq!(
            expanded.to_string(),
            quote!(
                pub struct Example;
            )
            .to_string()
        );
    }

    #[test]
    fn record_expansion_is_noop_and_rejects_malformed_ids() {
        let item = quote!(
            pub struct Example;
        );
        let expanded =
            expand_sc_lint(quote!(record("REQ-STO-0101", "ADR-RUN-0026")), item.clone()).unwrap();
        assert_eq!(expanded.to_string(), item.to_string());
        for args in [quote!(record()), quote!(record("REQ-STO-101"))] {
            let error = expand_sc_lint(args, item.clone()).unwrap_err();
            assert!(
                error
                    .to_compile_error()
                    .to_string()
                    .contains("compile_error"),
                "{error}"
            );
        }
    }

    #[test]
    fn site_allow_macro_accepts_valid_input_and_reports_structured_errors() {
        let item = quote!(
            #[cfg(unix)]
            pub fn current_uid() -> u32 {
                0
            }
        );
        let expanded = expand_sc_lint(
            quote!(allow(PORT - 010), reason = "intentionally POSIX-only"),
            item.clone(),
        )
        .expect("valid site allowance parses");
        assert_eq!(expanded.to_string(), item.to_string());

        let error = expand_sc_lint(
            quote!(allow(PORT - 010)),
            quote!(
                pub fn missing_reason() {}
            ),
        )
        .expect_err("invalid site allowance is rejected");
        let diagnostic = error.to_string();
        assert!(
            diagnostic.contains("DIRECTIVE.SITE_ALLOW.MISSING_REASON"),
            "{diagnostic}"
        );
        assert!(diagnostic.contains("site allow requires"), "{diagnostic}");
        assert!(diagnostic.contains("recovery: add reason"), "{diagnostic}");
    }
}
