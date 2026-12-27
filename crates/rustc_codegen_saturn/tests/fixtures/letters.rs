//! A field for a text, which is changed three times.
#![no_std]
#![no_main]

use hp48_rt::println;
use hp48_rt::screen::Screen;
use hp48_rt::ui::{Field, Form};

#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    let fields = [
        Field::text("Text", "ä~\n 1234567890123456"),
        Field::choice("Choice", &["one", "two"]),
    ];
    let mut form = Form::new("Test", fields);
    for _ in 0..3 {
        form.run(&mut screen, |_, _| Ok(()));
        println!("{}, {}", form.fields[0].as_str(), form.fields[1].index());
    }
}
