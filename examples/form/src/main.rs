//! A form with five fields, which calculates the payments for a loan.
//!
//! Up and down select a field. Type a name and numbers, and change the last field with
//! left and right. Letters need the ALPHA key. ENTER asks whether to leave the name and the
//! payment on the stack, and ON ends the program.
#![no_std]
#![no_main]

use core::fmt::Write;
use hp48_rt::screen::Screen;
use hp48_rt::ui::{self, Field, Form};
use hp48_rt::{Real, stack};

/// What to pay every month or year, or `None` if that is not possible.
fn payment([_, amount, interest, years, paid]: &[Field; 5]) -> Option<Real> {
    let amount = amount.value();
    if amount.is_negative() || interest.value().is_negative() {
        return None;
    }
    let per_year = Real::from([12, 1][paid.index()]);
    let rate = interest.value() / Real::from(100) / per_year;
    let count = (years.value() * per_year).to_int()?;
    let mut count = u32::try_from(count).ok()?;
    if rate.is_zero() {
        return amount.checked_div(Real::from(count));
    }

    // (1 + rate) to the power of `count`.
    let one = Real::from(1);
    let (mut growth, mut factor) = (one, one + rate);
    while count > 0 {
        if count % 2 == 1 {
            growth = growth.checked_mul(factor)?;
        }
        count /= 2;
        if count > 0 {
            factor = factor.checked_mul(factor)?;
        }
    }
    let payment = (amount * rate).checked_mul(growth)?;
    let payment = payment.checked_div(growth - one)?;
    // Real numbers have 12 digits. With 10 before the point, 2 are left after it.
    let large = Real::from(1_000_000_000);
    Some(payment + large - large)
}

#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    let fields = [
        Field::text("Name", "Car"),
        Field::number("Amount", "10000"),
        Field::number("Interest in %", "5"),
        Field::number("Years", "5"),
        Field::choice("Paid", &["monthly", "yearly"]),
    ];
    let mut form = Form::new("Loan", fields);
    while form.run(&mut screen, |fields, line| match payment(fields) {
        Some(payment) => write!(line, "Payment: {payment}"),
        None => write!(line, "Payment: -"),
    }) {
        let name = form.fields[0].as_str();
        let Some(payment) = payment(&form.fields) else {
            ui::message(&mut screen, name, "There is no payment\nfor these numbers.");
            continue;
        };
        let question = format_args!("The payment is {payment}.\nLeave it on the stack?");
        if ui::ask(&mut screen, name, question) {
            stack::push_text(name.as_bytes());
            stack::push(payment);
            return;
        }
    }
}
