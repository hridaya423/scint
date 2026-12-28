use proc_macro::TokenStream;
#[proc_macro]
pub fn seven(t: TokenStream) -> TokenStream {
    format!("({t}) + 7").parse().unwrap()
}
