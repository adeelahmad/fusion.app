//! The Photos app's side tried for real on an iPhone simulator's library, which holds only what the test put there
//! (`rust/tools/photos_sim.sh`; never the person's own library). Without arguments it's the helper, which runs in the
//! simulator; with a folder and a command, it brings that helper's library to the folder and says what came.

use std::path::PathBuf;
use std::process::{Command, ExitCode};

use fusion_photos::bring::{Folder, Want};
use fusion_photos::library::{self, Photos};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(to) = args.next().map(PathBuf::from) else {
        // (on macOS itself this would be the library of whoever runs it)
        if library::here() {
            eprintln!("This reads a simulator's photos only. Run rust/tools/photos_sim.sh.");
            return ExitCode::FAILURE;
        }
        return ExitCode::from(u8::from(library::serve() != 0));
    };
    let command: Vec<String> = args.collect();
    let done = (|| -> Result<bool, Box<dyn std::error::Error>> {
        let mut photos = Photos::new(move || {
            let mut c = Command::new(command.first().map_or("", String::as_str));
            c.args(command.iter().skip(1));
            c
        });
        let things = photos.list(&mut |_| true)?;
        for t in &things {
            println!("{}", serde_json::to_string(t)?);
        }
        let r = Folder::open(&to)?.bring(
            &things,
            &[],
            Want {
                hidden: true,
                deleted: false,
            },
            &mut photos,
            &|_| None,
            &mut |_| true,
        )?;
        println!("{}", serde_json::to_string(&r)?);
        Ok(r.whole() && !things.is_empty())
    })();
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
