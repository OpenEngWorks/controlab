//! Optional differential test. Normal cargo test never launches MATLAB.
use mscript::{Session, Value};
use std::fs;
use std::process::Command;

#[test]
#[ignore = "requer MATLAB local; executar explicitamente com --ignored"]
fn compare_against_local_matlab() {
    let cases = [
        "2+3*4",
        "-2^2",
        "2^3^2",
        "2^-2",
        "[1 -2 3]",
        "[1 - 2]",
        "[1:3;4:6]",
        "A=[1 2;3 4]; A*A",
        "A=[1 2;3 4]; A.*A",
        "A=[1 2;3 4]; A^2'",
        "A=[1 2;3 4]; A(:)",
        "A=[1 2;3 4]; A(:,2)",
        "A=[1 2;3 4]; A([1 3])",
        "A=[1;2;3]; A([3 1])",
        "A=[1 2 3]; A([3;1])",
        "A=[1 2]; A([])",
        "3:-1:1",
        "numel(0:0.1:0.3)",
        "size(1:0)",
        "size([])",
        "sum([])",
        "mean([])",
        "sum([1 2;3 4])",
        "sum([1 2;3 4],2)",
        "sum(zeros(0,3))",
        "mean([1 2;3 4])",
        "zeros(3)",
        "ones([2 3])",
        "eye(2,3)",
        "reshape(1:6,2,3)",
        "linspace(1,3,1)",
        "sin(linspace(0,pi,5))",
        "[0 2;1 3]\\[4;7]",
        "[4 7]/[0 1;2 3]",
        "[2 0;0 4]^-1",
        "det([1 2;3 4])",
        "det([])",
        "det(ones(2))",
        "zeros()",
        "ones()",
        "eye()",
        "zeros(-1,3)",
        "ones(2,-1)",
        "eye([3 2])",
        "true(2,1)",
        "false(2)",
        "islogical(false)",
        "logical([-2 0 3])",
        "double([true false])",
        "isreal(complex(1,0))",
        "ndims(zeros(1,2,3,1))",
        "size(ones(2,3,4))",
        "length(zeros(0,4))",
        "numel(ones(2,3,4))",
        "A=reshape(1:24,[2 3 4]);A(1,end,end)",
        "reshape(1:24,2,[],4)",
        "A=reshape(1:24,2,3,4);[m,n]=size(A);[m n]",
        "sum(reshape(1:24,2,3,4),3)",
        "mean(reshape(1:24,2,3,4),2)",
        "sum(true(1,2))",
        "mean(zeros(2,0),2)",
        "sum(zeros(0,3,2),1)",
        "A=1:4;A([2 2 2])=[7 8 9];A(:)",
        "A=1:6;A(logical([1 0 1;0 0 0]))",
        "A=reshape(1:6,2,3);A(logical([1 0 1 0 0 0]))",
        "A=1:3;A(false)",
        "A=1;A([1;1])",
        "A=1:5;A(end:-2:1)",
        "A=1:5;A(A>3)=-2;A(:)",
        "A=[1 2;3 4];A(:,2)=[7 8];A(:)",
        "A=1:4;(A>2)&~(A==4)",
        "1:0:3",
        "0.3:-0.1:0",
        "(0:0.1:0.3)==0.3",
        "(0:0.1:1)==0.7",
        "linspace(0,1,3.7)",
        "linspace(0,1,-2)",
        "linspace(0,1,0.3)",
        "[1 (2+3)]",
        "[1,2,]",
        "[1 2]+[1;2]",
        "[1 2].*[2;3]",
        "[1 2]./[2;3]",
        "[1 2].\\[2;3]",
        "2.^(1:4)",
        "2.^(1i)",
        "2^1i",
        "1i^2",
        "1i^(-1)",
        "isreal(1i^4)",
        "(-4)^0.5",
        "real([-1i 1+2i])",
        "imag(3+4i)",
        "conj([1+2i 3-4i])",
        "complex([1 2],[-3 4])",
        "A=[1+2i 3-4i];A'",
        "A=[1+2i 3-4i];A.'",
        "A=[1+2i 3-4i];A*A'",
        "1i/0",
        "(1+1i)/0",
        "(1+2i)\\(2+3i)",
        "sqrt([-4 0 4])",
        "log([-1 1])",
        "exp(1+2i)",
        "abs(3+4i)",
        "sin(1+2i)",
        "cos(1+2i)",
        "tan(1+2i)",
        "tan(1+800i)",
        "2~=3",
        "(1+1i)<(1+2i)",
        "(1>=2)|(1<=2)",
        "sin(pi/2)",
        "eps+0",
        "NaN==NaN",
        "1/0",
        "0/0",
        "[-1 0 1].^2",
        "sum([1i -1i])",
        "mean([1+2i 3-4i])",
    ];
    let dir = std::env::temp_dir().join(format!("mscript-reference-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let output_path = dir.join("values.csv");
    let script_path = dir.join("reference.m");
    let matlab_quote = |s: &str| s.replace('\'', "''");
    let mut script = format!(
        "fid=fopen('{}','w');\nassert(fid>=0);\n",
        matlab_quote(&output_path.to_string_lossy())
    );
    for source in cases {
        script.push_str("clearvars -except fid;\n");
        script.push_str(&format!(
            r#"eval('{};');
v=ans;
fprintf(fid,'%d,%d,%d',islogical(v),isreal(v),ndims(v));
fprintf(fid,',%d',size(v));
if ~isempty(v)
    fprintf(fid,',%.17g',real(v(:)));
    fprintf(fid,',%.17g',imag(v(:)));
end
fprintf(fid,'\n');
"#,
            matlab_quote(source)
        ));
    }
    script.push_str(
        "fclose(fid);\nassert(strcmp(strtrim(evalc('disp(class(1+2i))')), 'double'));\n\
         assert(strcmp(strtrim(evalc('disp(class(false(0,2)))')), 'logical'));\n\
         assert(strcmp(strtrim(evalc('disp(class(double(true)))')), 'double'));\n",
    );
    fs::write(&script_path, script).unwrap();
    let launcher =
        std::env::var("CONTROLAB_MATLAB_PATH").unwrap_or_else(|_| "/usr/local/bin/matlab".into());
    let result = Command::new("timeout")
        .arg("90")
        .arg(launcher)
        .args(["-nodisplay", "-nosplash", "-batch"])
        .arg(format!(
            "run('{}')",
            matlab_quote(&script_path.to_string_lossy())
        ))
        .env("MATLAB_PREFDIR", dir.join("prefs"))
        .current_dir(&dir)
        .output()
        .expect("não foi possível iniciar MATLAB");
    assert!(result.status.success(), "MATLAB falhou ({})", result.status);
    let reference = fs::read_to_string(output_path).unwrap();
    let lines: Vec<&str> = reference.lines().collect();
    assert_eq!(lines.len(), cases.len());
    let mut failures = Vec::new();
    for (source, line) in cases.into_iter().zip(lines) {
        let expected: Vec<f64> = line.split(',').map(|n| n.parse().unwrap()).collect();
        let mut session = Session::new();
        if let Err(e) = session.execute(source) {
            failures.push(format!("{source}: {e}"));
            continue;
        }
        let Some(Value::Numeric(actual)) = session.get("ans") else {
            panic!("sem ans: {source}");
        };
        let rank = expected[2] as usize;
        let shape: Vec<_> = expected[3..3 + rank].iter().map(|&d| d as usize).collect();
        let values = &expected[3 + rank..];
        let n = actual.data().len();
        if actual.shape() != shape
            || actual.is_complex() != (expected[1] == 0.)
            || (actual.dtype() == mscript::DataType::Logical) != (expected[0] == 1.)
            || values.len() != 2 * n
        {
            failures.push(format!("{source}: {:?} vs {expected:?}", actual));
            continue;
        }
        for (i, &b) in values.iter().enumerate() {
            let a = if i < n {
                actual.data()[i]
            } else {
                actual.element(i - n).im
            };
            if !(a == b
                || (a.is_nan() && b.is_nan())
                || (a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-12 * b.abs().max(1.0)))
            {
                failures.push(format!("{source}: ControLAB={a}, MATLAB={b}"));
                break;
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    println!("{} casos concordam com MATLAB local", cases.len());
    fs::remove_dir_all(dir).unwrap();
}
