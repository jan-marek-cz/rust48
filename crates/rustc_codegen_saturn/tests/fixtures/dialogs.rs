//! A form that scrolls, a list that does, and the ends of all dialogs.
#![no_std]
#![no_main]

use core::fmt::Write;
use hp48_rt::println;
use hp48_rt::screen::Screen;
use hp48_rt::ui::{self, Field, Form};

const FRUIT: [&str; 9] = [
    "Apple",
    "Banana",
    "Cherry",
    "Date",
    "Elderberry",
    "Fig",
    "Grape",
    "Lemon",
    "Mango",
];

#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    let fields = [
        Field::number("First", "-1x2.5"),
        Field::choice("Second", &["one", "two", "three"]),
        Field::number("Third", ""),
        Field::number("Fourth", "12345678901"),
        Field::number("Fifth", "0.05"),
    ];
    let mut form = Form::new("Test", fields);
    println!("{}", form.fields[3].value());
    let mut changes = 0;
    for _ in 0..2 {
        let done = form.run(&mut screen, |fields, line| {
            changes += 1;
            write!(line, "{}", fields[0].value())
        });
        println!("{done} {changes}");
        for i in [0, 2, 3, 4] {
            println!("{}", form.fields[i].value());
        }
        println!("{}", form.fields[1].index());
    }
    screen.clear();
    println!("{:?}", ui::choose(&mut screen, "Fruit", &FRUIT, 1));
    screen.clear();
    println!("{:?}", ui::choose(&mut screen, "Fruit", &FRUIT[..2], 7));
    screen.clear();
    println!("{:?}", ui::choose(&mut screen, "Fruit", &FRUIT[..2], 0));
    screen.clear();
    println!("{:?}", ui::choose(&mut screen, "Fruit", &[], 0));
    for _ in 0..3 {
        println!("{}", ui::ask(&mut screen, "Question", "Really?"));
    }
    ui::message(&mut screen, "", format_args!("{} changes", changes));
}
