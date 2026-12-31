use crate::cues::{Read, read};
use crate::{dates, hidden, mrz};

const TODAY: &str = "2026-12-27";

fn value<'a>(r: &'a Read, key: &str) -> &'a str {
    r.fields
        .iter()
        .find(|f| f.key == key)
        .map_or("", |f| f.value.as_str())
}

/// The specimen of ICAO 9303, nobody's passport.
pub const SPECIMEN: &str = "PASSPORT\nUtopia\nP<UTOERIKSSON<<ANNA<MARIA<<<<<<<<<<<<<<<<<<<\nL898902C36UTO7408122F1204159ZE184226B<<<<<10";

#[test]
fn days_as_documents_write_them() {
    let d = |t: &str| dates::parse(t);
    assert_eq!(d("4 March 2031"), Some(("2031-03-04".into(), true)));
    assert_eq!(d("04 MAR 2031"), Some(("2031-03-04".into(), true)));
    assert_eq!(d("04 MAR/MARS 31"), Some(("2031-03-04".into(), true)));
    assert_eq!(d("March 4, 2031"), Some(("2031-03-04".into(), true)));
    assert_eq!(d("2031-03-04"), Some(("2031-03-04".into(), true)));
    assert_eq!(d("25/12/2027"), Some(("2027-12-25".into(), true)));
    assert_eq!(d("12/25/2027"), Some(("2027-12-25".into(), true)));
    assert_eq!(d("03/04/2027"), Some(("2027-04-03".into(), false)));
    assert_eq!(d("31/02/2027"), None);
    assert_eq!(d("soon"), None);
    assert_eq!(dates::number("1970-01-01"), Some(0));
    assert_eq!(
        dates::number("2027-01-01")
            .zip(dates::number("2026-01-01"))
            .map(|(a, b)| a - b),
        Some(365)
    );
}

#[test]
fn a_passport_is_read_from_its_machine_lines() {
    let m = mrz::find(SPECIMEN, TODAY).unwrap();
    assert_eq!(
        (m.what, m.surname.as_str(), m.given.as_str()),
        ('P', "ERIKSSON", "ANNA MARIA")
    );
    let r = read("scan 12.jpg", SPECIMEN, TODAY).unwrap();
    assert_eq!(r.kind.id, "passport");
    assert_eq!(value(&r, "number"), "L898902C3");
    assert_eq!(value(&r, "name"), "Anna Maria Eriksson");
    assert_eq!(value(&r, "born"), "1974-08-12");
    assert_eq!(value(&r, "expires"), "2012-04-15");
    assert_eq!(r.names, ["Anna Maria Eriksson"]);
}

#[test]
fn a_passport_is_read_from_its_labels() {
    let r = read(
        "scan.pdf",
        "PASSPORT\nPassport No.: XA1234567\nSurname and names\nDate of birth / Date de naissance\n12 AUG 1990\n\
         Nationality: Utopian\nDate of issue: 05/06/2021   Date of expiry: 25/12/2030\nIssuing authority: Utopia Office",
        TODAY,
    )
    .unwrap();
    assert_eq!(r.kind.id, "passport");
    assert_eq!(value(&r, "number"), "XA1234567");
    assert_eq!(value(&r, "born"), "1990-08-12");
    assert_eq!(value(&r, "expires"), "2030-12-25");
    assert_eq!(value(&r, "issuer"), "Utopia Office");
    let issued = r.fields.iter().find(|f| f.key == "issued").unwrap();
    assert_eq!((issued.value.as_str(), issued.sure), ("2021-06-05", false));
    assert!(r.fields.iter().find(|f| f.key == "number").unwrap().secret);
}

#[test]
fn school_health_and_home_papers() {
    let r = read(
        "term 2.pdf",
        "Hillview Primary School\nReport Card\nStudent: Omar Rivers   Class: 3B\nTerm: 2\nMathematics A\nClass teacher: Ms Hale",
        TODAY,
    )
    .unwrap();
    assert_eq!((r.kind.id, r.kind.section), ("report_card", "education"));
    assert_eq!(r.names, ["Omar Rivers"]);
    assert_eq!(value(&r, "year"), "3B");
    let r = read(
        "scan.png",
        "Immunisation History Statement\nName of child\nOmar Rivers\nDate of birth: 4 May 2018\nVaccine: MMR\nDate given: 9 June 2019",
        TODAY,
    )
    .unwrap();
    assert_eq!(r.kind.id, "vaccination");
    assert_eq!(r.names, ["Omar Rivers"]);
    assert_eq!(value(&r, "given"), "2019-06-09");
    let r = read(
        "agreement.pdf",
        "RESIDENTIAL TENANCY AGREEMENT\nLandlord: Placeholder Homes\nTenants: Ann Rivers and Sam Rivers\n\
         Address of premises: 5 Example Street\nStart date: 1 February 2026\nEnd date: 31 January 2027\nWeekly rent: $500",
        TODAY,
    )
    .unwrap();
    assert_eq!(r.kind.id, "lease");
    assert_eq!(r.names, ["Ann Rivers", "Sam Rivers"]);
    assert_eq!(value(&r, "expires"), "2027-01-31");
    assert_eq!(value(&r, "address"), "5 Example Street");
}

#[test]
fn letters_that_only_mention_one_are_left_alone() {
    for (name, text) in [
        (
            "Re: trip",
            "Don't forget your passport tomorrow, and the tickets.",
        ),
        (
            "notes.txt",
            "Name the tenant who called. The doctor said the dose is fine.",
        ),
        (
            "Weekly news",
            "New vaccine research. School term starts soon. Invoice season is here.",
        ),
        ("recipe.pdf", "Date: enjoy with tea. Number of eggs: 4"),
    ] {
        assert!(read(name, text, TODAY).is_none(), "{name}");
    }
}

#[test]
fn a_file_name_counts() {
    assert_eq!(
        read("Ann_new-passport.pdf", "", TODAY).unwrap().kind.id,
        "passport"
    );
    assert_eq!(
        read("resume 2026.docx", "", TODAY).unwrap().kind.id,
        "resume"
    );
}

#[test]
fn numbers_after_a_label_are_masked_and_the_rest_is_not() {
    let m = |t: &str| hidden::mask(t);
    assert_eq!(
        m("Passport no: XA1234567, thanks").unwrap(),
        "Passport no: [hidden], thanks"
    );
    assert_eq!(m("my TFN is 123 456 782.").unwrap(), "my TFN is [hidden].");
    assert_eq!(
        m("BSB: 063-000 Account number: 1234 5678").unwrap(),
        "BSB: [hidden] Account number: [hidden]"
    );
    assert!(
        m(SPECIMEN)
            .unwrap()
            .lines()
            .skip(2)
            .all(|l| l == "[hidden]")
    );
    assert_eq!(m("Call me on 0400 000 000 at 5, order number 123456"), None);
    assert_eq!(m("no digits here"), None);
    let answer = serde_json::json!({"text": SPECIMEN}).to_string();
    assert!(!m(&answer).unwrap().contains("L898902C3"));
}

#[test]
fn everyone_a_lease_names_is_whose_it_is() {
    let text = "Residential Tenancy Agreement\nTenant: Alex Rivers\nTenant: Sara Rivers\nLandlord: Example Homes";
    let r = crate::cues::read("agreement.pdf", text, "2026-12-27").unwrap();
    assert_eq!(r.kind.id, "lease");
    assert_eq!(r.names, ["Alex Rivers", "Sara Rivers"]);
}

/// What the reader of pictures makes of a photographed passport: labels in one column and values in the next, and the
/// strip's `<` lost.
#[test]
fn a_photographed_passport_is_read() {
    let r = read(
        "Theo's passport.jpg",
        "UTOPIA\nPASSPORT\nSurname\nHARTLEY\nNationality\nUTOPIAN\nDate of birth\n14 AUG 2017\nDate of issue\n18 MAR 2022\n\
         Given names\nTHEO\nPassport No\nX12345678\nPlace of birth\nPELLWORTH\nDate of expiry\n06 MAR 2027\nSPECIMEN\n\
         P-UTOHARTLEY-THEO<-3?3<33\nX123456785UT01708141M2703062<<<<<<<<<<<<<<00",
        TODAY,
    )
    .unwrap();
    assert_eq!(r.kind.id, "passport");
    assert_eq!(value(&r, "number"), "X12345678");
    assert_eq!(value(&r, "expires"), "2027-03-06");
    assert_eq!(value(&r, "name"), "Theo Hartley");
    assert_eq!(r.names, ["Theo Hartley"]);
}

#[test]
fn a_lease_in_prose_names_its_tenants_and_its_days() {
    let r = read(
        "lease_final_v2 (1).pdf",
        "RESIDENTIAL TENANCY AGREEMENT\nThis lease is made on 1 July 2026 between Harbour Lettings Ltd (the Landlord) \
         and John Foo and\nNora Bar (the Tenants).\nProperty: 8 Quay Lane, Port Ellery.\nThe term is twelve months \
         beginning on 1 July 2026 and ending on 30 June 2027.\nRent: 1,450 dollars per month",
        TODAY,
    )
    .unwrap();
    assert_eq!(r.kind.id, "lease");
    assert_eq!(r.names, ["John Foo", "Nora Bar"]);
    assert_eq!(value(&r, "issuer"), "Harbour Lettings Ltd");
    assert_eq!(value(&r, "address"), "8 Quay Lane, Port Ellery.");
    assert_eq!(value(&r, "starts"), "2026-07-01");
    assert_eq!(value(&r, "expires"), "2027-06-30");
}

#[test]
fn an_insurance_says_its_days_in_one_line() {
    let r = read(
        "home insurance 2026.pdf",
        "Home insurance\nPolicy schedule\nPolicy holder: John Foo\nPeriod of insurance: from 1 March 2026 to 28 February 2027",
        TODAY,
    )
    .unwrap();
    assert_eq!(value(&r, "starts"), "2026-03-01");
    assert_eq!(value(&r, "expires"), "2027-02-28");
    // two days the wrong way round aren't a period
    let r = read(
        "home insurance.pdf",
        "Home insurance\nPolicy schedule\nchanged 1 March 2026 to 28 February 2025",
        TODAY,
    )
    .unwrap();
    assert_eq!(value(&r, "expires"), "");
}

#[test]
fn a_pupil_and_a_birth_certificate_in_spanish() {
    let r = read(
        "Lily report autumn.docx",
        "School report - Autumn term 2026\nPupil: Lily Foo    Class: 2B    School: Ellery Primary\nMaths\tB+",
        TODAY,
    )
    .unwrap();
    assert_eq!(r.names, ["Lily Foo"]);
    let r = read(
        "acta.pdf",
        "CERTIFICADO DE NACIMIENTO\nNombre: Tomas Bar\nFecha de nacimiento: 21 de mayo de 2015\nMadre: Nora Bar",
        TODAY,
    )
    .unwrap();
    assert_eq!(
        (r.kind.id, r.names[0].as_str()),
        ("birth_certificate", "Tomas Bar")
    );
    assert_eq!(value(&r, "born"), "2015-05-21");
    assert_eq!(
        dates::parse("3 juillet 2026"),
        Some(("2026-07-03".into(), true))
    );
    assert_eq!(
        dates::parse("3. Dezember 2026"),
        Some(("2026-12-03".into(), true))
    );
}

#[test]
fn a_receipt_needs_no_colons() {
    let r = read(
        "receipt.jpg",
        "RECEIPT\nCORNER GROCER\nBread 3.40\nTOTAL  15.55\nCard ****2210",
        TODAY,
    )
    .unwrap();
    assert_eq!((r.kind.id, value(&r, "amount")), ("receipt", "15.55"));
}

#[test]
fn a_passport_number_is_read_from_the_middle_of_its_line() {
    for top in [
        "Type P Code NOR Passport No. N4471830",
        "Type  Code  Passport No.\nP  NOR  N4471830",
    ] {
        let text = format!(
            "REPUBLIC OF NORLAND PASSPORT\n{top}\nSurname FOO\nGiven names JOHN ALBERT\nDate of birth 14 MAR 1984\nDate of expiry 02 FEB 2027"
        );
        let r = read("IMG_2231.jpg", &text, TODAY).unwrap();
        assert_eq!((r.kind.id, value(&r, "number")), ("passport", "N4471830"));
        assert_eq!(value(&r, "expires"), "2027-02-02");
    }
}

#[test]
fn an_insurance_with_its_days_in_a_sentence() {
    let r = read(
        "policy.pdf",
        "Home Insurance Policy Schedule\nInsurer: Bluewater Mutual\nPolicyholder: Nora Bar\nPolicy number: BW-203311\nPeriod of insurance: from 5 January 2025 to 4 January 2026\nBuildings and contents, 8 Quay Lane. Premium 612.00",
        TODAY,
    )
    .unwrap();
    assert_eq!(value(&r, "expires"), "2026-01-04");
}
