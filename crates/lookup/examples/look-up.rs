//! Looks something up for real: `look-up android <package>`, `look-up apple <bundle>` or `look-up song <title> <artist> [album]
//! [seconds]`, with "" for what is not known.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let at = |n: usize| args.get(n).map_or("", String::as_str);
    let found = match at(0) {
        "android" => lookup::google_play(at(1)).map(|listed| listed.map(|l| format!("{l:?}"))),
        "apple" => lookup::app_store_icon(at(1)),
        "song" => lookup::cover(at(1), at(2), at(3), std::time::Duration::from_secs_f64(at(4).parse().unwrap_or_default())).map(|found| found.map(|c| format!("{c:?}"))),
        _ => panic!("android, apple or song"),
    };
    match found {
        Ok(found) => println!("{}", found.as_deref().unwrap_or("nothing")),
        Err(lookup::NoAnswer) => println!("no answer"),
    }
}
